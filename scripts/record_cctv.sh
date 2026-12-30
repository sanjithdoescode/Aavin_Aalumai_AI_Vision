#!/usr/bin/env bash
# Record raw H.265/HEVC RTSP footage from the permanent Hi-Focus camera
# into segmented Matroska (.mkv) files without re-encoding, enforcing a
# single recorder lock, cumulative size cap, and free disk reserve.

set -eu
umask 007

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

ENV_CANDIDATE="${AAVIN_ENV_FILE:-/etc/aavin-vision/aavin-vision.env}"
if [[ "$ENV_CANDIDATE" != "/dev/null" && -f "$ENV_CANDIDATE" && -r "$ENV_CANDIDATE" ]]; then
    set -a
    # shellcheck disable=SC1090
    source "$ENV_CANDIDATE"
    set +a
elif [[ "${AAVIN_ENV_FILE:-}" != "/dev/null" && -f "${PROJECT_ROOT}/.env" && -r "${PROJECT_ROOT}/.env" ]]; then
    set -a
    # shellcheck disable=SC1091
    source "${PROJECT_ROOT}/.env"
    set +a
fi

CCTV_USER="${AAVIN_CCTV_USER:-admin}"
CCTV_PASS="${AAVIN_CCTV_PASS:-}"
CCTV_HOST="${AAVIN_CCTV_HOST:-192.168.1.2}"
CCTV_PORT="${AAVIN_CCTV_PORT:-554}"
CCTV_PATH="${AAVIN_CCTV_PATH:-live/ch0}"

if [[ -n "${AAVIN_CCTV_RTSP:-}" ]]; then
    RTSP_URL="${AAVIN_CCTV_RTSP}"
elif [[ -n "${CCTV_PASS}" ]]; then
    RTSP_URL="rtsp://${CCTV_USER}:${CCTV_PASS}@${CCTV_HOST}:${CCTV_PORT}/${CCTV_PATH}"
else
    echo "[ERROR] CCTV credentials not configured: set AAVIN_CCTV_RTSP or AAVIN_CCTV_PASS (see .env.example)." >&2
    exit 1
fi

# Segment duration in seconds (default: 300s = 5 minutes)
SEGMENT_SECONDS="${1:-${AAVIN_RECORD_SEGMENT_SEC:-300}}"


OUT_BASE="${AAVIN_RECORD_DIR:-${PROJECT_ROOT}/recordings}"
mkdir -p "${OUT_BASE}"

LOCK_FILE="${OUT_BASE}/recorder.lock"
exec 9>"${LOCK_FILE}"
if ! flock -n 9; then
    echo "[ERROR] Another recorder instance already holds ${LOCK_FILE}." >&2
    exit 1
fi

MAX_GIB="${AAVIN_MAX_RECORD_GIB:-50}"

MIN_FREE_BYTES="${AAVIN_MIN_FREE_DISK_BYTES:-$((5 * 1024 * 1024 * 1024))}"

if ! [[ "$SEGMENT_SECONDS" =~ ^[1-9][0-9]{0,5}$ && "$MAX_GIB" =~ ^[1-9][0-9]{0,7}$ && "$MIN_FREE_BYTES" =~ ^(0|[1-9][0-9]{0,17})$ ]]; then
    echo "[ERROR] Invalid recording duration or disk limits" >&2
    exit 1
fi
MAX_BYTES=$((MAX_GIB * 1024 * 1024 * 1024))

SESSION_DIR="${OUT_BASE}/session_$(date +%Y-%m-%d_%H-%M-%S)_$$"
mkdir -p "${SESSION_DIR}"

PID_FILE="${OUT_BASE}/recorder.pid"
echo $$ > "${PID_FILE}"

STOP_REQUESTED=0
GST_PID=""

cleanup() {
    trap '' INT TERM
    STOP_REQUESTED=1
    local status=0
    if [[ -n "$GST_PID" ]]; then
        kill -TERM "$GST_PID" 2>/dev/null || true
        # Bound a native EOS or NULL transition that never returns.
        if ! timeout 10s tail --pid="$GST_PID" -s 0.1 -f /dev/null; then
            kill -KILL "$GST_PID" 2>/dev/null || true
        fi
        wait "$GST_PID" || status=$?
    fi
    if (( status != 0 )); then
        echo "Recording finalization incomplete (status=$status)" >&2
    fi
    exit "$status"
}
trap 'rm -f "$PID_FILE"' EXIT
trap cleanup INT TERM

echo "[$(date '+%Y-%m-%d %H:%M:%S')] Recording started -> ${SESSION_DIR} (segment=${SEGMENT_SECONDS}s, cap=${MAX_GIB}GiB)"

PART=0
while [[ "${STOP_REQUESTED}" -eq 0 ]]; do
    PART=$((PART + 1))
    PART_PREFIX="$(printf 'part%03d' "${PART}")_$(date +%H%M%S)"
    OUT_PATTERN="${SESSION_DIR}/${PART_PREFIX}_%05d.mkv"

    if (( PART == 1 || PART % 20 == 0 )); then
        echo "Recording connection attempt $PART"
    fi

    env -u AAVIN_CCTV_PASS -u AAVIN_CCTV_RTSP GST_DEBUG=0 /usr/bin/python3 -I "${SCRIPT_DIR}/recorder.py" \
        "${OUT_PATTERN}" "${SEGMENT_SECONDS}" "${MAX_BYTES}" "${MIN_FREE_BYTES}" \
        <<< "${RTSP_URL}" &
    GST_PID=$!
    EXIT_CODE=0
    wait "${GST_PID}" || EXIT_CODE=$?
    GST_PID=""
    if (( EXIT_CODE == 2 || EXIT_CODE == 3 )); then
        echo "[ERROR] Recorder setup, retention or finalization failed, stopping." >&2
        exit "$EXIT_CODE"
    fi

    if [[ "${STOP_REQUESTED}" -eq 1 ]]; then
        break
    fi

    if (( PART == 1 || PART % 20 == 0 )); then
        echo "Pipeline interrupted (code=$EXIT_CODE). Reconnecting in 3s."
    fi
    sleep 3
done
