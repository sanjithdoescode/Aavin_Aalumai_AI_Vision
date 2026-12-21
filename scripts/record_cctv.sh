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

LOG_FILE="${SESSION_DIR}/recorder.log"
PID_FILE="${OUT_BASE}/recorder.pid"
echo $$ > "${PID_FILE}"

STOP_REQUESTED=0
GST_PID=""

cleanup() {
    STOP_REQUESTED=1
    echo "[$(date '+%Y-%m-%d %H:%M:%S')] Stop requested, finalizing active segment..." | tee -a "${LOG_FILE}"
    if [[ -n "${GST_PID}" ]] && kill -0 "${GST_PID}" 2>/dev/null; then
        # Let the recorder finalize the active fragment before closing it.
        kill -TERM "${GST_PID}" 2>/dev/null || true
        wait "${GST_PID}" 2>/dev/null || true
    fi
    rm -f "${PID_FILE}"
    echo "[$(date '+%Y-%m-%d %H:%M:%S')] Recorder stopped." | tee -a "${LOG_FILE}"
    exit 0
}

trap cleanup INT TERM

echo "[$(date '+%Y-%m-%d %H:%M:%S')] Recording started -> ${SESSION_DIR} (segment=${SEGMENT_SECONDS}s, cap=${MAX_GIB}GiB)" | tee -a "${LOG_FILE}"

PART=0
while [[ "${STOP_REQUESTED}" -eq 0 ]]; do
    PART=$((PART + 1))
    PART_PREFIX="$(printf 'part%03d' "${PART}")_$(date +%H%M%S)"
    OUT_PATTERN="${SESSION_DIR}/${PART_PREFIX}_%05d.mkv"

    echo "[$(date '+%Y-%m-%d %H:%M:%S')] Launching GStreamer pipeline (part ${PART}) -> ${OUT_PATTERN}" | tee -a "${LOG_FILE}"

    env -u AAVIN_CCTV_PASS -u AAVIN_CCTV_RTSP GST_DEBUG=0 /usr/bin/python3 -I "${SCRIPT_DIR}/recorder.py" \
        "${OUT_PATTERN}" "${SEGMENT_SECONDS}" "${MAX_BYTES}" "${MIN_FREE_BYTES}" \
        <<< "${RTSP_URL}" >> "${LOG_FILE}" 2>&1 &
    GST_PID=$!
    EXIT_CODE=0
    wait "${GST_PID}" || EXIT_CODE=$?
    GST_PID=""
    if [[ "${EXIT_CODE}" -eq 2 ]]; then
        echo "[ERROR] Recorder setup or retention failed, stopping." | tee -a "${LOG_FILE}" >&2
        rm -f "${PID_FILE}"
        exit 1
    fi

    if [[ "${STOP_REQUESTED}" -eq 1 ]]; then
        break
    fi

    echo "[$(date '+%Y-%m-%d %H:%M:%S')] Pipeline exited (code=${EXIT_CODE}); reconnecting in 3s..." | tee -a "${LOG_FILE}"
    sleep 3
done
