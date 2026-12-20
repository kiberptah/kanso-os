#!/usr/bin/env python3
"""Exercise Thunar's multi-tab confirmations under private Wayfire and XFConf."""

import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]


def main():
    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", "/"))
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        return subprocess.call([
            ROOT / "scripts/run-isolated-session.py", "--", "env", "LC_ALL=C.UTF-8",
            "timeout", "45", sys.executable, *sys.argv,
        ])

    thunar = str(Path(sys.argv[1]).resolve()) if len(sys.argv) > 1 else "thunar"
    ui = runpy.run_path(str(ROOT / "scripts/tests/test-thunar-chooser.py"))
    wait, find, atspi = ui["wait_for"], ui["find"], ui["Atspi"]
    press, views, click = ui["press"], ui["views"], ui["click"]
    config = Path(os.environ["XDG_CONFIG_HOME"])
    (Path.home() / ".config").symlink_to(config)
    os.environ["XDG_DATA_HOME"] = str(Path.home() / ".local/share")
    skel = ROOT / "configs/skel"
    shutil.copytree(skel / ".config/kanso", config / "kanso")
    shutil.copytree(skel / ".local/share/themes", Path.home() / ".local/share/themes")
    ui["start_session"](thunar)
    folder = Path.home() / "Projects"
    folder.mkdir()
    # Closing the last window exits this process. Keep it separate from the
    # session helpers, which must stay alive through every wait.
    process = subprocess.Popen(
        [thunar, folder], cwd=Path.home(),
        env={**os.environ, "NO_AT_BRIDGE": "0", "G_DEBUG": "fatal-criticals"},
    )
    desktop = atspi.get_desktop(0)
    title = "Projects - Thunar"
    parent = wait(title, lambda: find(desktop, title, atspi.Role.FRAME))
    tabs = wait("tabs", lambda: find(parent, None, atspi.Role.PAGE_TAB_LIST))

    def prompt(pane=False):
        heading = "Close split pane?" if pane else "Close window?"
        if pane:
            press("KEY_F3")
        else:
            press("KEY_LEFTCTRL", "KEY_Q")
        modal = wait(heading, lambda: find(desktop, heading, atspi.Role.DIALOG))
        wait("transient", lambda: views().get(heading, {}).get("parent") == views()[title]["id"])
        cancel = find(modal, "Cancel", atspi.Role.PUSH_BUTTON)
        wait("Cancel focused", lambda: cancel.get_state_set().contains(atspi.StateType.FOCUSED))
        return modal

    def count_panes(widget):
        if widget.get_role() == atspi.Role.PAGE_TAB_LIST:
            return 1
        return sum(count_panes(child) for child in widget if child)

    def dismissed():
        wait("return to Thunar", lambda: list(views()) == [title] and views()[title]["activated"])

    for count in (2, 3):
        press("KEY_LEFTCTRL", "KEY_T")
        wait("new tab", lambda: tabs.get_child_count() == count)

    dialog = prompt()
    assert find(dialog, "This will close 3 open tabs.", atspi.Role.LABEL)
    click(dialog, "Do not ask me again", atspi.Role.CHECK_BOX)
    press("KEY_ESC")
    dismissed()
    assert tabs.get_child_count() == 3
    prompt()
    press("KEY_ENTER")
    dismissed()
    assert tabs.get_child_count() == 3
    click(prompt(), "Close Tab")
    dismissed()
    wait("only current tab closed", lambda: tabs.get_child_count() == 2)

    # F3 opens the second pane and keeps the first focused. Focus the new pane
    # so the next F3 targets the original two-tab pane.
    press("KEY_F3")
    wait("split view", lambda: count_panes(parent) == 2)
    area = views()[title]["base-geometry"]
    ui["wayfire"]("stipc/move_cursor", x=area["x"] + area["width"] * 0.85,
                  y=area["y"] + area["height"] * 0.5)
    ui["wayfire"]("stipc/feed_button", combo="BTN_LEFT", mode="full")
    dialog = prompt(pane=True)
    assert find(dialog, "This will close 2 tabs in the other pane.", atspi.Role.LABEL)
    assert not find(dialog, "Close Tab", atspi.Role.PUSH_BUTTON)
    click(dialog, "Do not ask me again", atspi.Role.CHECK_BOX)
    click(dialog, "Cancel")
    dismissed()
    click(prompt(pane=True), "Close Pane")
    dismissed()
    wait("one pane", lambda: count_panes(parent) == 1)

    press("KEY_LEFTCTRL", "KEY_T")
    dialog = prompt()
    click(dialog, "Do not ask me again", atspi.Role.CHECK_BOX)
    click(dialog, "Close Window")
    assert process.wait(timeout=5) == 0
    wait("window closed", lambda: not views())
    result = subprocess.check_output(
        ["xfconf-query", "-c", "thunar", "-p", "/misc-confirm-close-multiple-tabs"], text=True,
    )
    assert result.strip() == "false"
    print("PASS: safe defaults, tab counts, window and pane actions, opt-out only on confirmation.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
