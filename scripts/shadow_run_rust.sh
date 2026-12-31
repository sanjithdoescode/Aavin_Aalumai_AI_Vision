#!/usr/bin/env bash
# ===============================================================================
#   AAVIN VISION AI - RUST SHADOW RUN / OVERNIGHT SOAK HARNESS (PORT 5001)
# ===============================================================================
# Runs `aavin-server` against an isolated AAVIN_DATA_DIR on a separate port.
#
# Examples:
#   ./scripts/shadow_run_rust.sh --seconds 30 --sample-interval 5 --source file:part001_170914_00000.mkv
#   ./scripts/shadow_run_rust.sh --hours 8    --source file:part001_170914_00000.mkv
#   ./scripts/shadow_run_rust.sh --hours 24   --source cctv --port 5001

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
BIN="${AAVIN_SHADOW_BIN:-$PROJECT_ROOT/rust_backend/target/release/aavin-server}"

PORT="${AAVIN_SHADOW_PORT:-5001}"
HOST="127.0.0.1"
SOURCE="file:part001_170914_00000.mkv"
DURATION_SECS=28800 # 8 hours default
SAMPLE_SECS=auto
DATA_DIR=""
KEEP_DATA=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --port) PORT="$2"; shift 2 ;;
        --host) HOST="$2"; shift 2 ;;
        --source) SOURCE="$2"; shift 2 ;;
        --hours)
            [[ "$2" =~ ^[0-9]+([.][0-9]+)?$ ]] || { echo "Invalid hours" >&2; exit 2; }
            DURATION_SECS="$(awk -v hours="$2" 'BEGIN { printf "%d", hours * 3600 }')"
            shift 2 ;;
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

if [[ ! "$DURATION_SECS" =~ ^[1-9][0-9]{0,9}$ ]]; then
    echo "[ERROR] Invalid duration" >&2
    exit 2
fi
if [[ "$SAMPLE_SECS" == auto ]]; then
    SAMPLE_SECS=$(( DURATION_SECS < 60 ? DURATION_SECS : 60 ))
fi
if [[ ! "$SAMPLE_SECS" =~ ^[1-9][0-9]{0,9}$ ]] ||
   (( SAMPLE_SECS > DURATION_SECS )); then
    echo "[ERROR] A positive duration covering at least one full sample interval is required" >&2
    exit 2
fi

if [[ ! -x "$BIN" ]]; then
    echo "[ERROR] Missing release binary: $BIN" >&2
    echo "Build it with: (cd \"$PROJECT_ROOT/rust_backend\" && cargo build --release --bin aavin-server)" >&2
    exit 1
fi

if [[ -z "$DATA_DIR" ]]; then
    DATA_DIR="$(mktemp -d /tmp/aavin_shadow_XXXXXX)"
else
    CANON_PROD="$(readlink -f "$PROJECT_ROOT/web_dashboard")"
    CANON_REQ="$(readlink -f "$DATA_DIR" 2>/dev/null || realpath -m "$DATA_DIR")"
    if [[ "$CANON_REQ" == "$CANON_PROD" || "$CANON_REQ" == "$CANON_PROD/"* ]]; then
        echo "[ERROR] Refusing shadow run against production data directory: $CANON_REQ" >&2
        exit 1
    fi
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

if python3 - "$HOST" "$PORT" <<'PY'
import socket, sys
host, port = sys.argv[1], int(sys.argv[2])
s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
s.settimeout(0.5)
try:
    in_use = s.connect_ex((host, port)) == 0
finally:
    s.close()
sys.exit(1 if in_use else 0)
PY
then
    :
else
    echo "[ERROR] Refusing shadow run: $HOST:$PORT already has a listening service" >&2
    exit 1
fi

echo "ts,elapsed_s,status,ready,persistence_ok,inference_ready,source_frame_id,decode_mode,capture_fps,inference_fps,pass1_p50_ms,pass1_p95_ms,pass2_p50_ms,track_p50_ms,db_write_ms,gpu_vram_mb,vm_rss_kb,vm_hwm_kb,threads,capture_errors,audit_errors,rtsp_reconnects,curl_rc,parse_ok" > "$METRICS_CSV"

echo "[*] Starting Rust shadow server on http://$HOST:$PORT (source=$SOURCE, duration=${DURATION_SECS}s)"
echo "[*] Isolated AAVIN_DATA_DIR: $DATA_DIR"
echo "[*] Metrics CSV: $METRICS_CSV"

LD_LIBRARY_PATH="$LD_LIBS:${LD_LIBRARY_PATH:-}" \
AAVIN_DATA_DIR="$DATA_DIR" \
AAVIN_PROJECT_ROOT="$PROJECT_ROOT" \
"$BIN" --host "$HOST" --port "$PORT" --source "$SOURCE" >"$SRV_LOG" 2>&1 &
SRV_PID=$!

PASSED=0
WARMUP_SECS="${AAVIN_SHADOW_WARMUP_SECS:-0}"
SAMPLES_SETTLED=0
TRANSPORT_FAILS=0
PARSE_FAILS=0
DEGRADED_SAMPLES=0
FID_SAMPLES=0
FIRST_FID=""
LAST_FID=""

cleanup() {
    if kill -0 "$SRV_PID" 2>/dev/null; then
        kill -TERM "$SRV_PID" 2>/dev/null || true
        for _ in $(seq 1 40); do
            kill -0 "$SRV_PID" 2>/dev/null || break
            sleep 0.1
        done
        kill -KILL "$SRV_PID" 2>/dev/null || true
    fi
    if [[ "$PASSED" -eq 0 ]]; then
        KEEP_DATA=1
        if [[ -d "$DATA_DIR" ]]; then
            echo "[!] Shadow qualification failed; preserving failure artifacts in $DATA_DIR" >&2
        fi
    fi
    if [[ "$KEEP_DATA" -eq 0 ]]; then
        rm -rf "$DATA_DIR"
    fi
}
trap cleanup EXIT

for _ in $(seq 1 60); do
    if ! kill -0 "$SRV_PID" 2>/dev/null; then
        echo "[ERROR] Shadow server exited during startup. Log:" >&2
        cat "$SRV_LOG" >&2
        exit 1
    fi
    if curl -sf --connect-timeout 2 --max-time 3 "http://$HOST:$PORT/healthz" >/dev/null 2>&1; then
        break
    fi
    sleep 0.25
done

if ! curl -sf --connect-timeout 2 --max-time 3 "http://$HOST:$PORT/healthz" >/dev/null 2>&1; then
    echo "[ERROR] Shadow server failed to become healthy. Log:" >&2
    cat "$SRV_LOG" >&2
    exit 1
fi

# Startup settling must not consume the sampling window. /proc/uptime
# is monotonic across wall-clock corrections on this Linux host.
uptime_cs() {
    local uptime
    read -r uptime _ < /proc/uptime
    printf '%s\n' "${uptime/./}"
}
sleep 2
START_CS=$(uptime_cs)
END_CS=$((START_CS + DURATION_SECS * 100))
FIRST_RSS=""
LAST_RSS=""

sample_once() {
    local now elapsed health curl_rc rss hwm threads eval_out parse_ok healthy_ok fid_str settled
    if ! kill -0 "$SRV_PID" 2>/dev/null; then
        echo "[ERROR] Shadow server process ($SRV_PID) exited before sampling!" >&2
        TRANSPORT_FAILS=$((TRANSPORT_FAILS + 1))
        return 1
    fi
    now=$(date +%Y-%m-%dT%H:%M:%S)
    elapsed=$(( ( $(uptime_cs) - START_CS ) / 100 ))
    curl_rc=0
    health=$(curl -sS --connect-timeout 2 --max-time 5 "http://$HOST:$PORT/healthz") || curl_rc=$?
    if ! kill -0 "$SRV_PID" 2>/dev/null; then
        echo "[ERROR] Shadow server process ($SRV_PID) exited during health sample!" >&2
        TRANSPORT_FAILS=$((TRANSPORT_FAILS + 1))
        return 1
    fi
    rss=$(awk '/^VmRSS:/ {print $2}' "/proc/$SRV_PID/status" 2>/dev/null || echo 0)
    hwm=$(awk '/^VmHWM:/ {print $2}' "/proc/$SRV_PID/status" 2>/dev/null || echo 0)
    threads=$(awk '/^Threads:/ {print $2}' "/proc/$SRV_PID/status" 2>/dev/null || echo 0)
    [[ -z "$FIRST_RSS" && "$rss" -gt 0 ]] && FIRST_RSS="$rss"
    [[ "$rss" -gt 0 ]] && LAST_RSS="$rss"

    eval_out=$(python3 - "$METRICS_CSV" "$now" "$elapsed" "$rss" "$hwm" "$threads" "$health" "$curl_rc" "$SOURCE" <<'PY'
import json, os, sys
metrics_csv, now, elapsed_s, rss, hwm, threads, raw, curl_rc_s, source = sys.argv[1:10]
curl_rc = int(curl_rc_s)
parse_ok = 0
d = {}
if curl_rc == 0 and raw.strip():
    try:
        parsed = json.loads(raw)
        if isinstance(parsed, dict):
            d = parsed
            parse_ok = 1
    except Exception:
        pass

st = d.get("stage_timings_ms") or {}
def g(k, f):
    return (st.get(k) or {}).get(f, 0.0)

status = str(d.get("status", "err"))
ready = d.get("ready")
persist = d.get("persistence_ok")
infer_ready = d.get("inference_ready")
infer_provider = d.get("inference_provider")
source_kind = d.get("source_kind")
pipeline_status = d.get("pipeline_status")
fid = d.get("source_frame_id")
fid_out = str(int(fid)) if isinstance(fid, (int, float)) and not isinstance(fid, bool) else "none"

if source == "sim":
    exp_kind, exp_pipe = "sim", "SIM"
elif source == "cctv" or source.lower().startswith(("rtsp://", "rtsps://")):
    exp_kind, exp_pipe = "cctv", "LIVE"
elif source.startswith("file:"):
    exp_kind, exp_pipe = "video", "REPLAY"
else:
    exp_kind, exp_pipe = "camera", "LIVE"

active_stream = source in ("sim", "cctv") or source.startswith("file:") or source.lower().startswith(("rtsp://", "rtsps://"))
require_infer = active_stream and os.environ.get("AAVIN_NO_INFER", "0") != "1"
provider_ok = (
    (isinstance(infer_provider, str) and bool(infer_provider.strip()) and infer_provider.lower() not in ("none", "disabled", "uninitialized"))
    if require_infer
    else True
)
healthy_ok = int(
    curl_rc == 0
    and parse_ok == 1
    and status == "ok"
    and (ready is True)
    and (persist is True)
    and (source_kind == exp_kind)
    and (pipeline_status == exp_pipe)
    and ((infer_ready is True) if require_infer else True)
    and provider_ok
)

row = [
    now, elapsed_s, status, ready if ready is not None else "none",
    persist if persist is not None else "none",
    infer_ready if infer_ready is not None else "none",
    fid_out, d.get("decode_mode", "UNK"),
    d.get("capture_fps", 0.0), d.get("inference_fps", 0.0),
    g("pass1", "p50"), g("pass1", "p95"), g("pass2", "p50"), g("track", "p50"),
    d.get("db_write_ms", 0.0), d.get("gpu_vram_mb", 0),
    rss, hwm, threads,
    d.get("capture_errors", 0), d.get("audit_errors", 0), d.get("rtsp_reconnect_count", 0),
    curl_rc, parse_ok,
]
with open(metrics_csv, "a", encoding="utf-8") as fh:
    fh.write(",".join(str(x) for x in row) + "\n")
print(f"{parse_ok} {healthy_ok} {fid_out}")
PY
    )
    read -r parse_ok healthy_ok fid_str <<< "$eval_out"
    tail -n 1 "$METRICS_CSV"

    settled=1
    if [[ "$elapsed" -lt "$WARMUP_SECS" ]]; then
        settled=0
    fi
    if [[ "$curl_rc" -ne 0 ]]; then
        TRANSPORT_FAILS=$((TRANSPORT_FAILS + 1))
    elif [[ "${parse_ok:-0}" -ne 1 ]]; then
        PARSE_FAILS=$((PARSE_FAILS + 1))
    fi
    if [[ "$settled" -eq 1 ]]; then
        SAMPLES_SETTLED=$((SAMPLES_SETTLED + 1))
        if [[ "${healthy_ok:-0}" -ne 1 ]]; then
            DEGRADED_SAMPLES=$((DEGRADED_SAMPLES + 1))
        fi
        if [[ "${fid_str:-none}" != "none" ]]; then
            FID_SAMPLES=$((FID_SAMPLES + 1))
            [[ -z "$FIRST_FID" ]] && FIRST_FID="$fid_str"
            LAST_FID="$fid_str"
        fi
    fi
}

sample_once || true
while true; do
    remaining=$(( END_CS - $(uptime_cs) ))
    (( remaining > 0 )) || break
    wait_cs=$(( SAMPLE_SECS * 100 ))
    if (( remaining < wait_cs )); then wait_cs=$remaining; fi
    printf -v delay '%d.%02d' "$((wait_cs / 100))" "$((wait_cs % 100))"
    sleep "$delay"
    if ! kill -0 "$SRV_PID" 2>/dev/null; then
        echo "[ERROR] Shadow server exited unexpectedly!" >&2
        tail -n 40 "$SRV_LOG" >&2
        exit 1
    fi
    sample_once || true
done

if [[ -n "$FIRST_RSS" && -n "$LAST_RSS" && "$FIRST_RSS" -gt 0 ]]; then
    DRIFT=$(awk "BEGIN { printf \"%.2f\", (($LAST_RSS - $FIRST_RSS) / $FIRST_RSS) * 100.0 }")
    echo "[*] Shadow run complete: first_rss=${FIRST_RSS}kB last_rss=${LAST_RSS}kB drift=${DRIFT}%"
fi

if [[ "$SAMPLES_SETTLED" -lt 1 ]]; then
    echo "[ERROR] Qualification failed: zero settled health samples recorded" >&2
    exit 1
fi
if [[ "$TRANSPORT_FAILS" -gt 0 ]]; then
    echo "[ERROR] Qualification failed: transport/timeout curl failures ($TRANSPORT_FAILS)" >&2
    exit 1
fi
if [[ "$PARSE_FAILS" -gt 0 ]]; then
    echo "[ERROR] Qualification failed: malformed JSON /healthz responses ($PARSE_FAILS)" >&2
    exit 1
fi
if [[ "$DEGRADED_SAMPLES" -gt 0 ]]; then
    echo "[ERROR] Qualification failed: $DEGRADED_SAMPLES degraded/non-persistent/unready settled sample(s)" >&2
    exit 1
fi
if [[ "$SOURCE" == "sim" || "$SOURCE" == "cctv" || "$SOURCE" == file:* || "$SOURCE" == rtsp://* || "$SOURCE" == rtsps://* ]]; then
    if [[ "$SAMPLES_SETTLED" -lt 2 || "$FID_SAMPLES" -lt 2 || "$LAST_FID" -le "$FIRST_FID" ]]; then
        echo "[ERROR] Qualification failed: active source did not advance across >=2 settled samples (settled=$SAMPLES_SETTLED, fid_samples=$FID_SAMPLES, first=${FIRST_FID:-none}, last=${LAST_FID:-none})" >&2
        exit 1
    fi
fi

STOP_DEADLINE_SECS="${AAVIN_SHADOW_STOP_TIMEOUT_SECS:-10}"
echo "[*] Requesting clean SIGTERM shutdown (budget=${STOP_DEADLINE_SECS}s)..."
kill -TERM "$SRV_PID" 2>/dev/null || true
STOP_DEADLINE_CS=$(( $(uptime_cs) + STOP_DEADLINE_SECS * 100 ))
while kill -0 "$SRV_PID" 2>/dev/null; do
    if (( $(uptime_cs) >= STOP_DEADLINE_CS )); then
        echo "[ERROR] Shadow server did not exit within ${STOP_DEADLINE_SECS}s on SIGTERM; sending SIGKILL" >&2
        kill -KILL "$SRV_PID" 2>/dev/null || true
        wait "$SRV_PID" 2>/dev/null || true
        exit 1
    fi
    sleep 0.1
done
STOP_RC=0
wait "$SRV_PID" || STOP_RC=$?
if (( STOP_RC != 0 )); then
    echo "[ERROR] Shadow server exited non-zero on SIGTERM (exit=$STOP_RC)" >&2
    tail -n 40 "$SRV_LOG" >&2
    exit 1
fi

PASSED=1
echo "[*] Shadow qualification PASSED (samples=$SAMPLES_SETTLED, first_fid=${FIRST_FID:-none}, last_fid=${LAST_FID:-none})"
echo "[*] Saved metrics CSV: $METRICS_CSV (kept=$KEEP_DATA)"
