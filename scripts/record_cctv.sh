#!/usr/bin/env bash
# Record raw H.265/HEVC RTSP footage from the permanent Hi-Focus camera
# into segmented Matroska (.mkv) files without re-encoding.

set -u

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

CCTV_USER="${AAVIN_CCTV_USER:-admin}"
CCTV_PASS="${AAVIN_CCTV_PASS:-Aavinaalumai_12}"
CCTV_HOST="${AAVIN_CCTV_HOST:-192.168.1.2}"
CCTV_PORT="${AAVIN_CCTV_PORT:-554}"
CCTV_PATH="${AAVIN_CCTV_PATH:-live/ch0}"
RTSP_URL="${AAVIN_CCTV_RTSP:-rtsp://${CCTV_USER}:${CCTV_PASS}@${CCTV_HOST}:${CCTV_PORT}/${CCTV_PATH}}"

# Segment duration in seconds (default: 300s = 5 minutes)
SEGMENT_SECONDS="${1:-${AAVIN_RECORD_SEGMENT_SEC:-300}}"
MAX_SIZE_TIME_NS=$((SEGMENT_SECONDS * 1000000000))

OUT_BASE="${AAVIN_RECORD_DIR:-${PROJECT_ROOT}/recordings}"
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

echo "[$(date '+%Y-%m-%d %H:%M:%S')] Recording started -> ${SESSION_DIR} (segment=${SEGMENT_SECONDS}s)" | tee -a "${LOG_FILE}"

PART=0
while [[ "${STOP_REQUESTED}" -eq 0 ]]; do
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
