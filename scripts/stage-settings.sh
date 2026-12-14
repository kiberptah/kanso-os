#!/usr/bin/env bash
set -euo pipefail

# Include the library and its workspace metadata without shipping the gallery.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
dest="${1:?Usage: stage-settings.sh OUTPUT.tar.gz}"
tar -C "$root/apps" --sort=name --mtime=@0 --owner=0 --group=0 \
    --numeric-owner --mode=go=rX,u+rw --exclude=target \
    -cf - kanso-settings/{Cargo.toml,Cargo.lock,SPEC.md,crates} \
    kanso-settings/{kanso-settings,kanso-bluetooth}.desktop \
    kanso-studio/Cargo.toml kanso-studio/crates/kanso-ui \
    | gzip -n > "$dest"
