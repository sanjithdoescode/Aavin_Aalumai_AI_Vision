#!/usr/bin/env bash
# Preserve the entry point used by installed systemd units and desktop shortcuts.
set -e

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec "$ROOT_DIR/scripts/launch_dashboard.sh" "$@"
