#!/usr/bin/env bash
# Watch recordings directory and stop aavin-recorder.service when total size
# exceeds MAX_GIB GiB OR free filesystem space drops below MIN_FREE_DISK_BYTES.

set -u

RECORDINGS_DIR="${AAVIN_RECORD_DIR:-/home/aavin/Projects/Aavin-RFDETR/recordings}"
MAX_GIB="${1:-50}"
MAX_BYTES=$((MAX_GIB * 1024 * 1024 * 1024))
MIN_FREE_BYTES="${AAVIN_MIN_FREE_DISK_BYTES:-$((5 * 1024 * 1024 * 1024))}"
POLL_SEC="${AAVIN_RECORD_WATCH_POLL_SEC:-60}"
LOG_FILE="${RECORDINGS_DIR}/cap_watcher.log"

mkdir -p "${RECORDINGS_DIR}"
echo "[$(date '+%Y-%m-%d %H:%M:%S')] Watcher started: cap=${MAX_GIB} GiB (${MAX_BYTES} B), min_free=${MIN_FREE_BYTES} B" >> "${LOG_FILE}"

stop_recorder_verified() {
    if ! systemctl stop aavin-recorder.service; then
        echo "[$(date '+%Y-%m-%d %H:%M:%S')] [ERROR] systemctl stop aavin-recorder.service failed." >> "${LOG_FILE}"
        return 1
    fi
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        if ! systemctl is-active --quiet aavin-recorder.service; then
            echo "[$(date '+%Y-%m-%d %H:%M:%S')] aavin-recorder.service confirmed stopped." >> "${LOG_FILE}"
            return 0
        fi
        sleep 1
    done
    echo "[$(date '+%Y-%m-%d %H:%M:%S')] [ERROR] aavin-recorder.service remained active after stop." >> "${LOG_FILE}"
    return 1
}

while true; do
    if ! systemctl is-active --quiet aavin-recorder.service; then
        echo "[$(date '+%Y-%m-%d %H:%M:%S')] aavin-recorder.service is no longer active; exiting watcher." >> "${LOG_FILE}"
        exit 0
    fi

    CURRENT_BYTES="$(du -sb "${RECORDINGS_DIR}" 2>/dev/null | awk '{print $1}')"
    FREE_BYTES="$(df -PB1 "${RECORDINGS_DIR}" | awk 'NR==2 {print $4}')"
    if [[ -n "${CURRENT_BYTES}" && "${CURRENT_BYTES}" -gt "${MAX_BYTES}" ]] || [[ -n "${FREE_BYTES}" && "${FREE_BYTES}" -lt "${MIN_FREE_BYTES}" ]]; then
        CURRENT_HUMAN="$(du -sh "${RECORDINGS_DIR}" 2>/dev/null | awk '{print $1}')"
        echo "[$(date '+%Y-%m-%d %H:%M:%S')] Limit triggered (used=${CURRENT_HUMAN}/${CURRENT_BYTES}B, free=${FREE_BYTES}B). Stopping aavin-recorder.service..." >> "${LOG_FILE}"
        stop_recorder_verified
        exit $?
    fi

    sleep "${POLL_SEC}"
done
