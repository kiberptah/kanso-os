#!/usr/bin/env bash
set -euo pipefail

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
name="${1:?Usage: stage-session-app.sh APP OUTPUT.tar.gz}"
dest="${2:?Usage: stage-session-app.sh APP OUTPUT.tar.gz}"
if [[ -f "$root/apps/$name/crates/$name-ui/Cargo.toml" ]]; then
    exec bash "$root/scripts/stage-ui-app.sh" "$name" "$dest"
fi
# Headless session services require only the IPC library.
sources=("$name"/{Cargo.toml,Cargo.lock,SPEC.md,crates} kanso-ipc/{Cargo.toml,src})
tar -C "$root/apps" --sort=name --mtime=@0 --owner=0 --group=0 \
    --numeric-owner --mode=go=rX,u+rw --exclude=target \
    -cf - -- "${sources[@]}" | gzip -n > "$dest"
