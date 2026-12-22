#!/usr/bin/env bash
set -euo pipefail

# Cargo compiles with its normal caches. The target runner wraps each test
# executable in a private Wayland session before it can initialize GTK.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="$root/scripts/run-isolated-session.py -- env WLR_BACKENDS=headless \
    WLR_RENDERER=pixman GDK_BACKEND=wayland GIO_USE_VFS=local \
    LC_ALL=C.UTF-8 G_DEBUG=fatal-criticals timeout 30 cage --"
exec cargo test --locked --manifest-path apps/kanso-ui/Cargo.toml \
    --test visuals --test live_style --test segmented --test toggle --test scale --test scrollbar -- --include-ignored --test-threads=1
