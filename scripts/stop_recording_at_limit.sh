#!/usr/bin/env bash
# The service manager collects stderr. Keep logs off the footage volume.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RECORDINGS_DIR="${AAVIN_RECORD_DIR:-$ROOT/recordings}"
MAX_GIB="${1:-${AAVIN_MAX_RECORD_GIB:-50}}"
MIN_FREE_BYTES="${AAVIN_MIN_FREE_DISK_BYTES:-5368709120}"
POLL_SEC="${AAVIN_RECORD_WATCH_POLL_SEC:-60}"
unit=aavin-recorder.service

if ! [[ "$MAX_GIB" =~ ^[1-9][0-9]{0,7}$ && "$MIN_FREE_BYTES" =~ ^(0|[1-9][0-9]{0,17})$ && "$POLL_SEC" =~ ^[1-9][0-9]{0,5}$ ]]; then
    echo "Invalid recording cap, disk reserve or poll interval" >&2
    exit 2
fi
MAX_BYTES=$((MAX_GIB * 1024 * 1024 * 1024))
mkdir -p -- "$RECORDINGS_DIR"

recorder_state() {
    local props line load="" active="" result=""
    props="$(timeout 3s systemctl show "$unit" -p LoadState -p ActiveState -p Result)" || return 1
    while IFS= read -r line; do
        case "$line" in
            LoadState=*) load=${line#*=} ;;
            ActiveState=*) active=${line#*=} ;;
            Result=*) result=${line#*=} ;;
        esac
    done <<< "$props"
    [[ "$load" == loaded ]] || return 1
    case "$active" in
        active) echo active ;;
        inactive) [[ "$result" == success ]] || return 1; echo inactive ;;
        *) return 1 ;;
    esac
}

await_state() {
    local wanted="$1" state deadline=$((SECONDS + 10))
    local attempt
    for (( attempt=0; attempt<10 && SECONDS<deadline; attempt++ )); do
        if state="$(recorder_state)" && [[ "$wanted" == any || "$state" == "$wanted" ]]; then
            echo "$state"
            return 0
        fi
        sleep 1
    done
    echo "Cannot confirm recorder state ($wanted)" >&2
    return 1
}

disk_sample() {
    local used free
    used="$(timeout 30s du -sb -- "$RECORDINGS_DIR" | awk 'NR==1 {print $1} END {if (NR!=1) exit 1}')" || return 1
    free="$(timeout 5s df -PB1 -- "$RECORDINGS_DIR" | awk 'NR==2 {print $4} END {if (NR!=2) exit 1}')" || return 1
    [[ "$used" =~ ^(0|[1-9][0-9]{0,17})$ && "$free" =~ ^(0|[1-9][0-9]{0,17})$ ]] || return 1
    CURRENT_BYTES="$used"
    FREE_BYTES="$free"
}

while true; do
    state="$(await_state any)" || exit 1
    if [[ "$state" == inactive ]]; then exit 0; fi
    for attempt in 1 2 3; do
        if disk_sample; then break; fi
        if (( attempt == 3 )); then
            echo "Recording disk usage or free space is unavailable" >&2
            exit 1
        fi
        sleep 1
    done
    if (( CURRENT_BYTES > MAX_BYTES || FREE_BYTES < MIN_FREE_BYTES )); then
        echo "Recording limit reached. Stopping recorder." >&2
        timeout 30s systemctl stop "$unit" || exit 1
        await_state inactive >/dev/null
        exit 0
    fi
    sleep "$POLL_SEC"
done
