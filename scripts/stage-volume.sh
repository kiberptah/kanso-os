#!/usr/bin/env bash
set -euo pipefail

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
exec bash "$root/scripts/stage-session-app.sh" kanso-volume "${1:?Usage: stage-volume.sh OUTPUT.tar.gz}"
