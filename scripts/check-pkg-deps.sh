#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Post-build .pkg.tar.* dependency-bleed guard.
# Thin CLI wrapper around scripts/dep_policy.py (single source of truth shared with scripts/lint.py).

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"

if [[ $# -eq 0 ]]; then
    exec python3 -B "${SCRIPT_DIR}/dep_policy.py" --help
fi

exec python3 -B "${SCRIPT_DIR}/dep_policy.py" "$@"
