#!/usr/bin/env bash
set -euo pipefail

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
exec bash "$root/scripts/stage-ui-app.sh" kanso-settings "${1:?Usage: stage-settings.sh OUTPUT.tar.gz}"
