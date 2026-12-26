"""Run with scripts/run-isolated-session.py -- python3 scripts/tests/test_preview_close_resize.py /usr/bin/sfwbar"""

import os
import subprocess
import time

if __package__:
    from .test_sfwbar_wayfire_session import call, run_session, wait_for
else:
    from test_sfwbar_wayfire_session import call, run_session, wait_for


def exercise(binary, runtime, display, control, path):
    env = dict(os.environ, WAYLAND_DISPLAY=display, GIO_USE_VFS="local")
    libdir = binary.parent if (binary.parent / "libsfwbar.so").exists() else binary.parent.parent / "lib/sfwbar"
    env["LD_LIBRARY_PATH"] = str(libdir)
    (runtime / f"wayfire-{display}-.socket").symlink_to(path)
    config = runtime / "preview.config"
    config.write_text("""#Api2
Set ThicknessHint = "53px"
bar {
  edge = "right"
  layer = "top"
  css = "* { -GtkWidget-direction: bottom; }"
  taskbar {
    cols = 1
    icons = true
    labels = false
    group = popup
  }
  label {
    css = "* { -GtkWidget-vexpand: true; }"
  }
}
""")

    def views():
        return [(v["app-id"], v["geometry"]) for v in call(control, "window-rules/list-views") if v["mapped"]]

    def geometry(name):
        return next((rect for app, rect in views() if app == name), None)

    children = []
    try:
        for command in ([binary, "-f", config], ["foot"], ["foot"]):
            children.append(subprocess.Popen(command, env=env))
        bar = wait_for(lambda: geometry("sfwbar"), "taskbar")
        wait_for(lambda: sum(app == "foot" for app, _ in views()) == 2, "two terminals")
        time.sleep(0.3)
        call(control, "stipc/move_cursor", x=bar["x"] + bar["width"] // 2, y=16)
        popup = wait_for(lambda: geometry("sfwbar-preview"), "group preview")
        time.sleep(0.3)  # Let the opening animation finish.
        call(control, "stipc/move_cursor", x=popup["x"] + popup["width"] // 2,
             y=popup["y"] + popup["height"] // 4)
        time.sleep(0.1)
        call(control, "stipc/feed_button", combo="BTN_MIDDLE", mode="full")
        time.sleep(0.4)
        assert sum(app == "foot" for app, _ in views()) == 1
        remaining = geometry("sfwbar-preview")
        assert remaining and 0 < remaining["height"] < popup["height"] * 0.7, (popup, remaining)
        assert remaining["x"] + remaining["width"] == geometry("sfwbar")["x"], (bar, remaining, views())
    finally:
        for child in children:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    run_session(exercise)
