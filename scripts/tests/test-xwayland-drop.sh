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

cc -Wall -Wextra "$(dirname "$0")/xwayland-drop.c" -lX11 -o "$tmp/drop"
export WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_RENDERER=gles2
export WLR_RENDER_DRM_DEVICE="${WLR_RENDER_DRM_DEVICE:-/dev/dri/renderD128}"
cat > "$tmp/wayfire.ini" <<'INI'
[core]
plugins = autostart pixdecor ipc ipc-rules stipc
xwayland = true
[autostart]
autostart_wf_shell = false
display = echo "$WAYLAND_DISPLAY $DISPLAY $WAYFIRE_SOCKET" > "$XDG_RUNTIME_DIR/display"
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
read -r WAYLAND_DISPLAY DISPLAY WAYFIRE_SOCKET < "$tmp/display"
[[ $DISPLAY =~ ^:[0-9]+$ ]]
[[ -S $WAYFIRE_SOCKET ]]
export WAYLAND_DISPLAY DISPLAY WAYFIRE_SOCKET
timeout 15 python3 - "$tmp/drop" "$(dirname "$0")/../../configs/bin/kanso-kill-app" <<'PYTHON'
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


source = """
import gi
gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, Gtk
window = Gtk.Window(title="Wayland source")
window.set_default_size(300, 300)
area = Gtk.EventBox()
window.add(area)
area.drag_source_set(Gdk.ModifierType.BUTTON1_MASK,
                     [Gtk.TargetEntry.new("text/uri-list", 0, 0)], Gdk.DragAction.COPY)
area.connect("drag-data-get", lambda widget, context, data, info, timestamp:
             data.set_uris(["file:///tmp/drop%20test.aseprite"]))
window.show_all()
Gtk.main()
"""
sock = os.environ["WAYFIRE_SOCKET"]
with subprocess.Popen([sys.executable, "-c", source], env=dict(os.environ, GDK_BACKEND="wayland")) as gtk, \
     subprocess.Popen([sys.argv[1]]) as target:
    try:
        for title, x in (("Wayland source", 100), ("Xdnd target", 600)):
            for _ in range(100):
                views = ipc(sock, "window-rules/list-views", {})
                view = next((v for v in views if v["mapped"] and v["title"] == title), None)
                if view:
                    break
                time.sleep(0.05)
            else:
                raise RuntimeError(f"{title} failed to map")
            ipc(sock, "window-rules/configure-view",
                {"id": view["id"], "geometry": dict(x=x, y=100, width=300, height=300)})
        time.sleep(0.3)
        send("move_cursor", x=200, y=200)
        send("feed_button", combo="BTN_LEFT", mode="press")
        # Leave the target once, then return and drop.
        for x in (230, 280, 650, 700, 320, 280, 650, 700):
            time.sleep(0.08)
            send("move_cursor", x=x, y=200)
        time.sleep(0.1)
        send("feed_button", combo="BTN_LEFT", mode="release")
        sys.exit(target.wait(timeout=3))
    finally:
        gtk.terminate()
        if target.poll() is None:
            target.terminate()
PYTHON
kill -0 "$pid"
echo "PASS: XWayland delivered hover leave and preserved the dropped URI through selection transfer."
