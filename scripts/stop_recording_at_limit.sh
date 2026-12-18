#!/usr/bin/env bash
# Watch /home/aavin/Projects/Aavin-RFDETR/recordings and stop aavin-recorder.service
# once total size exceeds MAX_GIB GiB (default: 50 GiB).

set -u

RECORDINGS_DIR="${AAVIN_RECORD_DIR:-/home/aavin/Projects/Aavin-RFDETR/recordings}"
MAX_GIB="${1:-50}"
MAX_BYTES=$((MAX_GIB * 1024 * 1024 * 1024))
POLL_SEC=60
LOG_FILE="${RECORDINGS_DIR}/cap_watcher.log"

echo "[$(date '+%Y-%m-%d %H:%M:%S')] Watcher started: stopping aavin-recorder.service when ${RECORDINGS_DIR} > ${MAX_GIB} GiB (${MAX_BYTES} bytes)" >> "${LOG_FILE}"

while true; do
    if ! systemctl is-active --quiet aavin-recorder.service; then
        echo "[$(date '+%Y-%m-%d %H:%M:%S')] aavin-recorder.service is no longer active; exiting watcher." >> "${LOG_FILE}"
        exit 0
    fi

    CURRENT_BYTES="$(du -sb "${RECORDINGS_DIR}" 2>/dev/null | awk '{print $1}')"
    if [[ -n "${CURRENT_BYTES}" ]] && [[ "${CURRENT_BYTES}" -gt "${MAX_BYTES}" ]]; then
        CURRENT_HUMAN="$(du -sh "${RECORDINGS_DIR}" 2>/dev/null | awk '{print $1}')"
        echo "[$(date '+%Y-%m-%d %H:%M:%S')] Limit reached (${CURRENT_HUMAN} / ${CURRENT_BYTES} bytes > ${MAX_BYTES}). Stopping aavin-recorder.service..." >> "${LOG_FILE}"
        systemctl stop aavin-recorder.service
        echo "[$(date '+%Y-%m-%d %H:%M:%S')] aavin-recorder.service stopped." >> "${LOG_FILE}"
        exit 0
    fi

    sleep "${POLL_SEC}"
done
