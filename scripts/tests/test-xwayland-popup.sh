#!/usr/bin/env bash
# Run on Kanso with pixdecor installed. Pass a candidate Wayfire binary as $1.
set -euo pipefail

if [[ ${KANSO_ISOLATED_SESSION:-} != /tmp/kanso-test-*/run || ${KANSO_ISOLATED_SESSION:-} != "${XDG_RUNTIME_DIR:-}" ]]; then
    exec "$(dirname "$0")/../run-isolated-session.py" -- bash "$0" "$@"
fi
tmp=$XDG_RUNTIME_DIR
cleanup() {
    if [[ -n ${pid:-} ]]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" || true
    fi
}
trap cleanup EXIT

cc -Wall -Wextra "$(dirname "$0")/xwayland-popup.c" -lX11 -o "$tmp/popup"
export WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_RENDERER=gles2
export WLR_RENDER_DRM_DEVICE="${WLR_RENDER_DRM_DEVICE:-/dev/dri/renderD128}"
cat > "$tmp/wayfire.ini" <<'INI'
[core]
plugins = autostart pixdecor
xwayland = true
[autostart]
autostart_wf_shell = false
display = echo "$DISPLAY" > "$XDG_RUNTIME_DIR/display"
INI

"${1:-wayfire}" -d -c "$tmp/wayfire.ini" > "$tmp/log" 2>&1 &
pid=$!
for ((i = 0; i < 100; ++i)); do
    [[ ! -s "$tmp/display" ]] || break
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.1
done
if [[ ! -s "$tmp/display" ]] || ! grep -q 'libpixdecor.so' "/proc/$pid/maps"; then
    tail -30 "$tmp/log" >&2
    exit 1
fi
DISPLAY=$(<"$tmp/display")
[[ $DISPLAY =~ ^:[0-9]+$ ]]
export DISPLAY
timeout 10 "$tmp/popup"
kill -0 "$pid"
echo "PASS: Xwayland preserved all five popup positions with pixdecor loaded."
