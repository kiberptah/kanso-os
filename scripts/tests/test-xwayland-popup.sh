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
plugins = autostart pixdecor ipc stipc
xwayland = true
[autostart]
autostart_wf_shell = false
display = echo "$DISPLAY $WAYFIRE_SOCKET" > "$XDG_RUNTIME_DIR/display"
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
read -r DISPLAY WAYFIRE_SOCKET < "$tmp/display"
[[ $DISPLAY =~ ^:[0-9]+$ ]]
[[ -S $WAYFIRE_SOCKET ]]
export DISPLAY WAYFIRE_SOCKET
timeout 15 python3 - "$tmp/popup" "$(dirname "$0")/../../configs/bin/kanso-kill-app" <<'PYTHON'
import os
import runpy
import subprocess
import sys
import time

ipc = runpy.run_path(sys.argv[2])["wayfire_ipc_call"]


def send(method, **data):
    reply = ipc(os.environ["WAYFIRE_SOCKET"], "stipc/" + method, data)
    if reply != {"result": "ok"}:
        raise RuntimeError(f"{method} failed: {reply}")


with subprocess.Popen([sys.argv[1]], stdout=subprocess.PIPE, text=True) as client:
    x, y = map(int, client.stdout.readline().split())
    send("move_cursor", x=300, y=250)
    if client.stdout.readline().strip() != "source":
        raise RuntimeError("Pointer never entered the first X11 window")
    # One movement only. Another motion would correct the stale coordinates.
    send("move_cursor", x=x, y=y)
    time.sleep(0.1)
    for button in ("BTN_LEFT", "BTN_MIDDLE", "BTN_RIGHT"):
        for mode in ("press", "release"):
            send("feed_button", combo=button, mode=mode)
    sys.exit(client.wait())
PYTHON
kill -0 "$pid"
echo "PASS: Xwayland preserved all five popup positions and delivered all three buttons to the toast child."
