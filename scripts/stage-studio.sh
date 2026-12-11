#!/usr/bin/env bash
set -euo pipefail

# Produce the same checksummed source on any checkout, independent of file mtimes.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
dest="${1:?Usage: stage-studio.sh OUTPUT.tar.gz}"
tar -C "$root/apps/kanso-studio" --sort=name --mtime=@0 --owner=0 --group=0 \
    --numeric-owner --mode=go=rX,u+rw --transform='s,^,kanso-studio/,' \
    -cf - Cargo.toml Cargo.lock SPEC.md kanso-studio.desktop kanso-studio.svg crates \
    | gzip -n > "$dest"
