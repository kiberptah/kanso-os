#!/usr/bin/env bash
# Headless regression test for XWayland embedded child windows (e.g. CLAP/VST
# plugin UIs in REAPER) calling XSetInputFocus() after XReparentWindow().
# Pass a candidate Wayfire binary as $1 (defaults to wayfire in PATH).
set -euo pipefail

if [[ ${KANSO_ISOLATED_SESSION:-} != /tmp/kanso-test-*/run || ${KANSO_ISOLATED_SESSION:-} != "${XDG_RUNTIME_DIR:-}" ]]; then
    exec "$(dirname "$0")/../run-isolated-session.py" -- bash "$0" "$@"
fi
tmp=$XDG_RUNTIME_DIR
cleanup() {
    if [[ -n ${client_pid:-} ]]; then
        kill "$client_pid" 2>/dev/null || true
        wait "$client_pid" 2>/dev/null || true
    fi
    if [[ -n ${wf_pid:-} ]]; then
        kill "$wf_pid" 2>/dev/null || true
        wait "$wf_pid" 2>/dev/null || true
    fi
}
trap cleanup EXIT

cc -Wall -Wextra "$(dirname "$0")/xwayland-embedded-focus.c" -lX11 -o "$tmp/embedded-focus"

export WLR_BACKENDS=headless
export WLR_HEADLESS_OUTPUTS=1
export WLR_RENDERER=gles2
export WLR_RENDER_DRM_DEVICE="${WLR_RENDER_DRM_DEVICE:-/dev/dri/renderD128}"

cat > "$tmp/wayfire.ini" <<'INI'
[core]
plugins = autostart ipc ipc-rules vswitch
xwayland = true
vwidth = 2
vheight = 1

[autostart]
autostart_wf_shell = false
display = printf '%s\n%s\n' "$DISPLAY" "$WAYFIRE_SOCKET" > "$XDG_RUNTIME_DIR/env"
INI

"${1:-wayfire}" -d -c "$tmp/wayfire.ini" > "$tmp/log" 2>&1 &
wf_pid=$!

for ((i = 0; i < 100; ++i)); do
    [[ ! -s "$tmp/env" ]] || break
    kill -0 "$wf_pid" 2>/dev/null || break
    sleep 0.1
done

if [[ ! -s "$tmp/env" ]]; then
    tail -30 "$tmp/log" >&2
    exit 1
fi

{
    read -r DISPLAY
    read -r WAYFIRE_SOCKET
} < "$tmp/env"
[[ $DISPLAY =~ ^:[0-9]+$ ]]
[[ -S $WAYFIRE_SOCKET ]]
export DISPLAY WAYFIRE_SOCKET

"$tmp/embedded-focus" "$tmp/ready" &
client_pid=$!

for ((i = 0; i < 100; ++i)); do
    [[ ! -s "$tmp/ready" ]] || break
    kill -0 "$client_pid" 2>/dev/null || break
    sleep 0.1
done

if ! kill -0 "$client_pid" 2>/dev/null; then
    wait "$client_pid"
    exit 1
fi

if [[ ! -s "$tmp/ready" ]]; then
    echo "Timed out waiting for embedded-focus client readiness" >&2
    exit 1
fi

# Switch to an empty workspace (deactivating the XWayland host window with no
# other X11 window activated), then switch back so Wayfire reactivates host.
python3 - "$WAYFIRE_SOCKET" <<'PY'
import json, socket, struct, sys, time

sock_path = sys.argv[1]

def ipc(method, data=None):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.connect(sock_path)
    payload = json.dumps({"method": method, "data": data or {}}).encode()
    s.sendall(struct.pack("<I", len(payload)) + payload)
    hdr = s.recv(4)
    length = struct.unpack("<I", hdr)[0]
    buf = b""
    while len(buf) < length:
        buf += s.recv(length - len(buf))
    s.close()
    return json.loads(buf)

outputs = ipc("window-rules/list-outputs")
out_id = outputs[0]["id"]
ipc("vswitch/set-workspace", {"output-id": out_id, "x": 1, "y": 0})
time.sleep(0.25)
ipc("vswitch/set-workspace", {"output-id": out_id, "x": 0, "y": 0})
time.sleep(0.25)
PY

kill -USR1 "$client_pid"
wait "$client_pid"
client_pid=""
kill -0 "$wf_pid"
echo "PASS: XWayland preserved top-level host focus across embedded child XSetInputFocus and workspace refocus."
