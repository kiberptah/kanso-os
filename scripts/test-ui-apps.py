#!/usr/bin/env python3
"""Exercise native GTK app tests under a private headless display per profile."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
# These two existing layout tests run conditionally when a display is available.
# All other graphical cases in the UI crates use Rust's #[ignore] attribute.
LAYOUT = {
    "kanso-settings": "window::tests::no_settings_page_forces_window_minimum_size_above_baseline",
    "kanso-volume": "window::tests::mixer_rows_keep_state_and_resize_in_both_directions",
}


def discover():
    """Build with the caller's Cargo cache. Listing tests does not initialize GTK."""
    cases = []
    for manifest in sorted((ROOT / "apps").glob("*/crates/*-ui/Cargo.toml")):
        app = manifest.parents[2].name
        artifacts = subprocess.check_output([
            "cargo", "test", "--locked", "--manifest-path", manifest,
            "--no-run", "--message-format=json-render-diagnostics",
        ], text=True)
        tests = {}
        for record in map(json.loads, artifacts.splitlines()):
            exe = record.get("executable")
            if not exe or not record["profile"]["test"]:
                continue
            listing = subprocess.check_output([exe, "--list", "--ignored"], text=True)
            for line in listing.splitlines():
                if line.endswith(": test"):
                    tests[line.removesuffix(": test")] = exe
            if app in LAYOUT:
                name = LAYOUT[app]
                listing = subprocess.check_output([exe, "--list", "--exact", name], text=True)
                if f"{name}: test" in listing.splitlines():
                    tests[name] = exe
        if not tests or (app in LAYOUT and LAYOUT[app] not in tests):
            raise SystemExit(f"{app}: missing GTK tests in {manifest}")
        cases.extend((app, exe, name) for name, exe in tests.items())
    if not cases:
        raise SystemExit("No Kanso UI application tests found")
    return cases


def run_profile(mode, size, cases):
    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        raise SystemExit("Use make test-ui-apps to start an isolated session")
    config = Path(os.environ["XDG_CONFIG_HOME"])
    (Path.home() / ".config").symlink_to(config)
    for folder in ("kanso", "gtk-3.0"):
        shutil.copytree(ROOT / "configs/skel/.config" / folder, config / folder, dirs_exist_ok=True)
    (config / "kanso/theme-state").write_text(f"{mode}\n")
    (config / "kanso/tokens.css").write_text(f'@import url("tokens-{mode}.css");\n')
    theme = "adw-gtk3-dark" if mode == "dark" else "adw-gtk3"
    (config / "gtk-3.0/settings.ini").write_text(
        f"[Settings]\ngtk-application-prefer-dark-theme=0\ngtk-theme-name={theme}\n"
        f"gtk-font-name=Google Sans {size}\ngtk-icon-theme-name=Kanso-{mode.title()}\n"
    )
    for app, exe, name in cases:
        # Studio selects and tests its own modes and text sizes internally.
        if app == "kanso-studio" and (mode, size) != ("dark", "10"):
            continue
        print(f"{app} {mode} {size}pt — {name}", flush=True)
        # Each GTK test needs a fresh process with its own initialization thread.
        subprocess.run([exe, "--include-ignored", "--exact", name, "--test-threads=1"],
                       check=True, timeout=90)


def main():
    if len(sys.argv) == 5 and sys.argv[1] == "--profile":
        run_profile(sys.argv[2], sys.argv[3], json.loads(sys.argv[4]))
        return
    if len(sys.argv) != 1:
        raise SystemExit("Usage: make test-ui-apps")
    cases = json.dumps(discover())
    for mode in ("dark", "light"):
        for size in ("10", "15"):
            subprocess.run([
                ROOT / "scripts/run-isolated-session.py", "--", "env", "WLR_BACKENDS=headless",
                "WLR_RENDERER=pixman", "GDK_BACKEND=wayland", "GIO_USE_VFS=local",
                "LC_ALL=C.UTF-8", "G_DEBUG=fatal-criticals", "timeout", "240", "cage", "--",
                sys.executable, Path(__file__).resolve(), "--profile", mode, size, cases,
            ], check=True, cwd=ROOT)


if __name__ == "__main__":
    main()
