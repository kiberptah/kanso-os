#!/usr/bin/env bash
set -euo pipefail

# The daemon embeds kanso-ui. Keep the optional Studio gallery out of the archive.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
dest="${1:?Usage: stage-launcher.sh OUTPUT.tar.gz}"
tar -C "$root/apps" --sort=name --mtime=@0 --owner=0 --group=0 \
    --numeric-owner --mode=go=rX,u+rw --exclude=target \
    -cf - kanso-launcher/{Cargo.toml,Cargo.lock,SPEC.md,crates} \
    kanso-studio/Cargo.toml kanso-studio/crates/kanso-ui \
    | gzip -n > "$dest"
