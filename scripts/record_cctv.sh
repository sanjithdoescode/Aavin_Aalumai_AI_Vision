#!/usr/bin/env bash
# Record raw H.265/HEVC RTSP footage from the permanent Hi-Focus camera
# into segmented Matroska (.mkv) files without re-encoding, enforcing a
# single recorder lock, cumulative size cap, and free disk reserve.

set -u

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

MASKED_RTSP="$(printf '%s' "${RTSP_URL}" | sed -E 's#(rtsp://[^:/@]+:)[^@]+@#\1****@#')"

# Segment duration in seconds (default: 300s = 5 minutes)
SEGMENT_SECONDS="${1:-${AAVIN_RECORD_SEGMENT_SEC:-300}}"
MAX_SIZE_TIME_NS=$((SEGMENT_SECONDS * 1000000000))

OUT_BASE="${AAVIN_RECORD_DIR:-${PROJECT_ROOT}/recordings}"
mkdir -p "${OUT_BASE}"

LOCK_FILE="${OUT_BASE}/recorder.lock"
exec 9>"${LOCK_FILE}"
if ! flock -n 9; then
    echo "[ERROR] Another recorder instance already holds ${LOCK_FILE}." >&2
    exit 1
fi

MAX_GIB="${AAVIN_MAX_RECORD_GIB:-50}"
MAX_BYTES=$((MAX_GIB * 1024 * 1024 * 1024))
MIN_FREE_BYTES="${AAVIN_MIN_FREE_DISK_BYTES:-$((5 * 1024 * 1024 * 1024))}"

free_disk_bytes() {
    df -PB1 "${OUT_BASE}" | awk 'NR==2 {print $4}'
}

prune_oldest_recordings() {
    local current_bytes free_bytes victim parent_dir
    while true; do
        current_bytes="$(du -sb "${OUT_BASE}" 2>/dev/null | awk '{print $1}')"
        free_bytes="$(free_disk_bytes)"
        if [[ "${current_bytes:-0}" -le "${MAX_BYTES}" && "${free_bytes:-0}" -ge "${MIN_FREE_BYTES}" ]]; then
            return 0
        fi
        victim="$(find "${OUT_BASE}" -type f -name '*.mkv' -printf '%T@ %p\n' 2>/dev/null | sort -n | head -n 1 | cut -d' ' -f2-)"
        if [[ -z "${victim}" ]]; then
            if [[ "${free_bytes:-0}" -lt "${MIN_FREE_BYTES}" ]]; then
                return 1
            fi
            return 0
        fi
        rm -f "${victim}"
        parent_dir="$(dirname "${victim}")"
        rmdir "${parent_dir}" 2>/dev/null || true
    done
}

SESSION_DIR="${OUT_BASE}/session_$(date +%Y-%m-%d_%H-%M-%S)"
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
        # SIGINT triggers EOS in gst-launch-1.0 -e so the MKV header is finalized cleanly
        kill -INT "${GST_PID}" 2>/dev/null || true
        wait "${GST_PID}" 2>/dev/null || true
    fi
    rm -f "${PID_FILE}"
    echo "[$(date '+%Y-%m-%d %H:%M:%S')] Recorder stopped." | tee -a "${LOG_FILE}"
    exit 0
}

trap cleanup INT TERM

echo "[$(date '+%Y-%m-%d %H:%M:%S')] Recording started -> ${SESSION_DIR} (source=${MASKED_RTSP}, segment=${SEGMENT_SECONDS}s, cap=${MAX_GIB}GiB)" | tee -a "${LOG_FILE}"

PART=0
while [[ "${STOP_REQUESTED}" -eq 0 ]]; do
    if ! prune_oldest_recordings; then
        echo "[$(date '+%Y-%m-%d %H:%M:%S')] [ERROR] Free disk below ${MIN_FREE_BYTES} bytes after pruning; stopping recorder." | tee -a "${LOG_FILE}" >&2
        rm -f "${PID_FILE}"
        exit 1
    fi

    PART=$((PART + 1))
    PART_PREFIX="$(printf 'part%03d' "${PART}")_$(date +%H%M%S)"
    OUT_PATTERN="${SESSION_DIR}/${PART_PREFIX}_%05d.mkv"

    echo "[$(date '+%Y-%m-%d %H:%M:%S')] Launching GStreamer pipeline (part ${PART}) -> ${OUT_PATTERN}" | tee -a "${LOG_FILE}"

    gst-launch-1.0 -e \
        rtspsrc location="${RTSP_URL}" protocols=tcp latency=200 \
        ! rtph265depay \
        ! h265parse config-interval=-1 \
        ! splitmuxsink muxer=matroskamux max-size-time="${MAX_SIZE_TIME_NS}" location="${OUT_PATTERN}" \
        >> "${LOG_FILE}" 2>&1 &
    GST_PID=$!

    wait "${GST_PID}"
    EXIT_CODE=$?
    GST_PID=""

    if [[ "${STOP_REQUESTED}" -eq 1 ]]; then
        break
    fi

    echo "[$(date '+%Y-%m-%d %H:%M:%S')] Pipeline exited (code=${EXIT_CODE}); reconnecting in 3s..." | tee -a "${LOG_FILE}"
    sleep 3
done
