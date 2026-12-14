#!/usr/bin/env bash
set -euo pipefail

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
exec bash "$root/scripts/stage-ui-app.sh" kanso-studio "${1:?Usage: stage-studio.sh OUTPUT.tar.gz}"
