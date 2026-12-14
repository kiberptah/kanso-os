#!/usr/bin/env bash
set -euo pipefail

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
exec bash "$root/scripts/stage-session-app.sh" kanso-launcher "${1:?Usage: stage-launcher.sh OUTPUT.tar.gz}"
