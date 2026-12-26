"""Run via scripts/run-isolated-session.py -- python3 scripts/tests/test_preview_switch.py /usr/bin/sfwbar."""

import os
import subprocess
import time

if __package__:
    from .test_sfwbar_wayfire_session import call, run_session, wait_for
else:
    from test_sfwbar_wayfire_session import call, run_session, wait_for


def exercise(binary, runtime, display, control, path):
    libdir = binary.parent if (binary.parent / "libsfwbar.so").exists() else binary.parent.parent / "lib/sfwbar"
    env = dict(os.environ, WAYLAND_DISPLAY=display, GIO_USE_VFS="local",
               GSETTINGS_BACKEND="keyfile", LD_LIBRARY_PATH=str(libdir))
    (runtime / f"wayfire-{display}-.socket").symlink_to(path)

    def views(app):
        return [v for v in call(control, "window-rules/list-views") if v["mapped"] and v["app-id"] == app]

    def preview():
        panels = views("sfwbar-preview")
        assert len(panels) <= 1
        return panels[0] if panels else None

    def check(edge, animate):
        vertical = edge == "right"
        axis, span = ("y", "height") if vertical else ("x", "width")
        cross, depth = ("x", "width") if vertical else ("y", "height")
        config = runtime / "preview.config"
        config.write_text(f"""#Api2
bar {{
  edge = "{edge}"
  layer = "top"
  css = "* {{ -GtkWidget-direction: {'bottom' if vertical else 'right'}; }}"
  label {{
    value = " "
    css = "* {{ min-{span}: 300px; }}"
  }}
  taskbar {{
    {'cols' if vertical else 'rows'} = 1
    icons = true
    labels = false
    tooltips = true
    sort = false
    group = popup
  }}
  label {{
    css = "* {{ -GtkWidget-{'v' if vertical else 'h'}expand: true; }}"
  }}
}}
#CSS
window#taskbar_preview {{ background: transparent; }}
box#taskbar_preview_header {{ background: #00ff00; }}
#taskbar_preview_thumb {{ min-width: 200px; min-height: 116px; }}
""")
        subprocess.run(["gsettings", "set", "org.gnome.desktop.interface", "enable-animations",
                        str(animate).lower()], env=env, check=True)
        proc = subprocess.Popen([binary, "-f", config], env=env)
        try:
            wait_for(lambda: views("sfwbar"), "taskbar")

            time.sleep(0.35)
            panel = views("sfwbar")[0]["geometry"]

            def hover(index):
                coords = {axis: 316 + index * 38, cross: int(panel[cross] + panel[depth] / 2)}
                call(control, "stipc/move_cursor", **coords)

            hover(0)
            first = wait_for(preview, "initial preview")
            time.sleep(0.3)
            original = preview()["geometry"]

            def switch(index):
                hover(index)
                frames = []
                green = []
                until = time.monotonic() + 0.55
                while time.monotonic() < until:
                    view = preview()
                    assert view and view["id"] == first["id"], "preview unmapped or replaced"
                    rect = view["geometry"]
                    assert rect[cross] + rect[depth] == panel[cross], (rect, panel)
                    frames.append((rect[axis], rect[span]))
                    if not vertical and animate:
                        # The bright header fades through intermediate shades in each direction.
                        region = f'100,{int(rect["y"])+10} 550x1'
                        ppm = subprocess.check_output(["grim", "-t", "ppm", "-g", region, "-"],
                                                      env=env, timeout=3)
                        row = ppm.split(b"\n", 3)[-1]
                        green.append(max(g - r for r, g in zip(row[::3], row[1::3])))
                    else:
                        time.sleep(0.006)
                for values in zip(*frames):
                    assert values[0] != values[-1], frames
                    assert list(values) == sorted(values, reverse=values[0] > values[-1]), frames
                    assert (len(set(values)) > 2) == animate, frames
                if green:
                    low = green.index(min(green))
                    assert green[0] > 220 and green[-1] > 220, green
                    assert any(35 < level < 215 for level in green[:low]), green
                    assert any(35 < level < 215 for level in green[low + 1:]), green

            switch(1)
            switch(0)
            assert preview()["geometry"] == original
            hover(1)
            time.sleep(0.2)
            hover(0)
            time.sleep(0.5)
            assert preview()["id"] == first["id"] and preview()["geometry"] == original
            call(control, "stipc/move_cursor", x=20, y=20)
            wait_for(lambda: not preview(), "dismissal after switching")
            print(f"PASS {edge} preview switches, animations={animate}")
        finally:
            proc.terminate()
            proc.wait(timeout=5)
            wait_for(lambda: not views("sfwbar"), "taskbar shutdown")

    children = []
    try:
        for app in ("single", "grouped", "grouped"):
            count = len(views(app)) + 1
            children.append(subprocess.Popen(["foot", "-a", app], env=env))
            wait_for(lambda: len(views(app)) == count, app)
        check("bottom", True)
        check("right", True)
        check("bottom", False)
    finally:
        for child in children:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    run_session(exercise, extra_plugins="ext-toplevel")
