#!/usr/bin/env bash
set -euo pipefail

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
name="${1:?Usage: stage-session-app.sh APP OUTPUT.tar.gz}"
dest="${2:?Usage: stage-session-app.sh APP OUTPUT.tar.gz}"
# Embed only the sources of the shared libraries needed by this daemon.
sources=("$name"/{Cargo.toml,Cargo.lock,SPEC.md,crates} kanso-ipc/{Cargo.toml,src})
if [[ "$name" == kanso-volume || "$name" == kanso-launcher ]]; then
    sources+=(kanso-studio/Cargo.toml kanso-studio/crates/kanso-ui)
fi
tar -C "$root/apps" --sort=name --mtime=@0 --owner=0 --group=0 \
    --numeric-owner --mode=go=rX,u+rw --exclude=target \
    -cf - -- "${sources[@]}" | gzip -n > "$dest"
