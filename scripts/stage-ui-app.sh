#!/usr/bin/env bash
set -euo pipefail

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
name="${1:?Usage: stage-ui-app.sh APP OUTPUT.tar.gz}"
dest="${2:?Usage: stage-ui-app.sh APP OUTPUT.tar.gz}"
if [[ ! "$name" =~ ^kanso-[a-z0-9-]+$ || ! -f "$root/apps/$name/crates/$name-ui/Cargo.toml" ]]; then
    echo "Expected a native Kanso UI application, got '$name'." >&2
    exit 2
fi

# Preserve checkout-relative Cargo paths and include_str! inputs. Each app
# carries just the library sources, never the gallery or visual baselines.
sources=("apps/$name"/{Cargo.toml,Cargo.lock,SPEC.md,crates} apps/kanso-ui/{Cargo.toml,src}
         configs/skel/.config/kanso/{tokens-dark,tokens-light,typography,extruded,geometry}.css)
for library in kanso-drives kanso-taskbar kanso-ipc kanso-wayfire-ipc kanso-files kanso-search-config; do
    if grep -Eq "^[[:space:]]*${library}"'(\.[a-z_]+)?[[:space:]]*=' "$root/apps/$name"/crates/*/Cargo.toml; then
        sources+=("apps/$library"/{Cargo.toml,src})
    fi
done
case "$name" in
    kanso-settings) sources+=(apps/kanso-settings/{kanso-settings,kanso-bluetooth}.desktop
                              configs/skel/.config/sfwbar/sfwbar.config) ;;
    kanso-storage) sources+=(apps/kanso-storage/kanso-storage.desktop) ;;
    kanso-studio) sources+=(apps/kanso-studio/kanso-studio.{desktop,svg}) ;;
    kanso-paint) sources+=(apps/kanso-paint/kanso-paint.{desktop,svg,xml}) ;;
    kanso-archives) sources+=(apps/kanso-archives/kanso-archives.{desktop,tap}) ;;
    kanso-appimage) sources+=(apps/kanso-appimage/{kanso-appimage.desktop,kanso-appimage.thumbnailer,systemd}) ;;
    kanso-flatpak) sources+=(apps/kanso-flatpak/kanso-flatpak.{desktop,thumbnailer}) ;;
    kanso-prompter) sources+=(apps/kanso-prompter/org.gnome.keyring.SystemPrompter.service) ;;
    kanso-media) sources+=(apps/kanso-media/{kanso-media.desktop,kanso-media.service,capture/{Makefile,kanso-output-v1.xml,capture.c,capture.h,sources.c,video.c,video.h,transfer.c,transfer.h},performance/{Makefile,clean-output.hpp,performance.cpp,kanso-media-performance.xml}}) ;;
    kanso-share-picker) sources+=(apps/kanso-share-picker/kanso-share-picker.desktop) ;;
esac
tar -C "$root" --sort=name --mtime=@0 --owner=0 --group=0 \
    --numeric-owner --mode=go=rX,u+rw --exclude=target \
    -cf - -- "${sources[@]}" | gzip -n > "$dest"
