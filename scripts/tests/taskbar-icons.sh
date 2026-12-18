#!/usr/bin/env bash
set -euo pipefail

# Pass the Meson build directory to test an uninstalled sfwbar.
cd "$(dirname "$0")/../.."
libdir=$(realpath "${1:-/usr/lib/sfwbar}")
if [[ -z ${KANSO_ISOLATED_SESSION:-} || ${KANSO_ISOLATED_SESSION:-} != "${XDG_RUNTIME_DIR:-}" ]]; then
  exec scripts/run-isolated-session.py -- scripts/tests/taskbar-icons.sh "$libdir"
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# shellcheck disable=SC2046
cc -Wall -Werror scripts/tests/taskbar-icons.c -L"$libdir" -Wl,-rpath,"$libdir" \
  -lsfwbar $(pkg-config --cflags --libs gtk+-3.0) -o "$work/test"
mkdir -p "$XDG_DATA_HOME/applications"
cat > "$XDG_DATA_HOME/applications/kanso-test-path-90321.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Kanso icon fixture
Exec=true
Icon=/usr/share/icons/Papirus/48x48/apps/firefox.svg
DESKTOP
broadwayd :97 &
for _ in {1..100}; do
  [[ -S "$XDG_RUNTIME_DIR/broadway98.socket" ]] && break
  sleep 0.02
done
GDK_BACKEND=broadway BROADWAY_DISPLAY=:97 "$work/test"
