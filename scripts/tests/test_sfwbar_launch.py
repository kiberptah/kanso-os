#!/usr/bin/env python3
"""Compile the taskbar launch path against GIO and a disposable launcher."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


REPO_ROOT = Path(__file__).resolve().parents[2]
PACKAGE = REPO_ROOT / "packages" / "sfwbar"
DESKTOP_ID = "org.example.Test app;literal.desktop"
DASH_DESKTOP_ID = "-leading-dash.desktop"

HARNESS = r"""
#include <gio/gdesktopappinfo.h>
#include <signal.h>
#include <stdlib.h>

static gboolean released;
static gboolean resolve_null;
static gboolean fail_first_action;

static void release ( gpointer data, GObject *obj )
{
  (void)data;
  (void)obj;
  released = TRUE;
}

static GDesktopAppInfo *app_info_desktop_resolve ( const gchar *app_id,
    const gchar *desktop_id )
{
  GDesktopAppInfo *app;
  (void)app_id;
  if(resolve_null)
    return NULL;
  app = g_desktop_app_info_new(desktop_id);
  g_assert_nonnull(app);
  g_object_weak_ref(G_OBJECT(app), release, NULL);
  return app;
}

static void exec_cmd ( const gchar *cmd ) { g_print("exec_cmd %s\n", cmd); }
static void exec_launch ( GDesktopAppInfo *app )
{
  (void)app;
  g_print("local app\n");
}
static gboolean app_info_launch_desktop_action ( GDesktopAppInfo *app,
    const gchar *action )
{
  (void)app;
  if(fail_first_action && g_str_equal(action, "New-Window"))
  {
    g_print("local action failed %s\n", action);
    return FALSE;
  }
  g_print("local action %s\n", action);
  return TRUE;
}

/* LAUNCH_CODE */

int main ( int argc, char **argv )
{
  if(argc >= 2 && g_str_equal(argv[1], "launch"))
  {
    const gchar *res = g_getenv("RESULT");
    /* A synchronous wait in the taskbar would deadlock this handshake. */
    for(int i = 0; i < 1000 && !g_file_test("returned", G_FILE_TEST_EXISTS); i++)
      g_usleep(1000);
    if(!g_file_test("returned", G_FILE_TEST_EXISTS))
      return 127;
    for(int i = 1; i < argc; i++)
      g_print("arg %s\n", argv[i]);
    if(g_str_equal(res, "signal"))
      raise(SIGTERM);
    if(g_str_equal(res, "decline-first"))
      return (argc == 5 && g_str_equal(argv[2], "--action=New-Window")) ? 3 : 0;
    return atoi(res);
  }
  if(argc >= 2 && g_str_equal(argv[1], "--check-labels"))
  {
    GKeyFile *kf = g_key_file_new();
    GDesktopAppInfo *app;
    gchar *label;
    g_key_file_set_string(kf, "Desktop Entry", "Type", "Application");
    g_key_file_set_string(kf, "Desktop Entry", "Name", " <b>Test\n\xe2\x80\xae&App</b> ");
    g_key_file_set_string(kf, "Desktop Entry", "Exec", "/usr/bin/true");
    app = g_desktop_app_info_new_from_keyfile(kf);
    label = app_info_notify_label(app);
    g_print("%s\n", label);
    g_free(label);
    g_object_unref(app);
    label = app_info_notify_label(NULL);
    g_print("%s\n", label);
    g_free(label);
    g_key_file_unref(kf);
    return 0;
  }
  if(argc >= 2 && g_str_equal(argv[1], "--binary-fallback"))
  {
    resolve_null = TRUE;
    g_print("found=%d\n", app_info_launch_app_impl("mytool", NULL, FALSE));
    g_print("missing=%d\n", app_info_launch_app_impl("no-such-tool", NULL, FALSE));
    return 0;
  }
  if(g_getenv("FAIL_FIRST_ACTION"))
    fail_first_action = TRUE;
  g_assert_true(app_info_launch_app_impl("different-app-id", argv[1], atoi(argv[2])));
  g_assert_true(g_file_set_contents("returned", "", 0, NULL));
  while(!released)
    g_main_context_iteration(NULL, TRUE);
  return 0;
}
"""


def extract_new_file(diff_text: str, rel_path: str) -> str:
    """Extract a newly added file block cleanly from a unified diff."""
    lines = diff_text.splitlines()
    marker = f"+++ b/{rel_path}"
    idx = lines.index(marker) + 1
    if not lines[idx].startswith("@@ "):
        raise ValueError(f"missing hunk header for {rel_path}")
    idx += 1
    extracted = []
    while idx < len(lines):
        line = lines[idx]
        if line.startswith(("diff --git ", "--- ", "+++ ", "@@ ", "\\ ")):
            break
        if not line.startswith("+"):
            raise ValueError(f"unexpected line in new file {rel_path}: {line!r}")
        extracted.append(line[1:])
        idx += 1
    return "\n".join(extracted)


def find_real_launcher() -> Path | None:
    cli_src = REPO_ROOT / "apps/kanso-launcher/crates/kanso-launcher-cli/src/main.rs"
    src_mtime = cli_src.stat().st_mtime if cli_src.is_file() else 0.0
    local_bins = [
        p
        for p in (
            REPO_ROOT / "apps/kanso-launcher/target/release/kanso-launcher",
            REPO_ROOT / "apps/kanso-launcher/target/debug/kanso-launcher",
        )
        if p.is_file() and os.access(p, os.X_OK) and p.stat().st_mtime >= src_mtime
    ]
    if local_bins:
        return max(local_bins, key=lambda p: p.stat().st_mtime)
    installed = shutil.which("kanso-launcher")
    if installed and os.access(installed, os.X_OK):
        return Path(installed)
    return None


class TestTaskbarLaunch(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        missing = None
        if not shutil.which("cc") or not shutil.which("pkg-config"):
            missing = "requires cc and pkg-config"
        else:
            flags = subprocess.run(
                ["pkg-config", "--cflags", "--libs", "gio-unix-2.0"],
                capture_output=True,
                text=True,
            )
            if flags.returncode:
                missing = "requires gio-unix-2.0"
        if missing:
            if os.environ.get("CI"):
                raise RuntimeError(f"CI must not skip taskbar launch tests: {missing}")
            raise unittest.SkipTest(missing)
        build = tempfile.TemporaryDirectory()
        cls.addClassCleanup(build.cleanup)
        cls.exe = Path(build.name) / "taskbar-test"
        code = extract_new_file(
            (PACKAGE / "taskbar-launch.patch").read_text(encoding="utf-8"),
            "src/appinfo-launch.h",
        )
        subprocess.run(
            ["cc", "-Wall", "-Wextra", "-Werror", "-x", "c", "-", "-o", cls.exe, *flags.stdout.split()],
            input=HARNESS.replace("/* LAUNCH_CODE */", code),
            text=True,
            check=True,
        )

    def launch(
        self,
        result,
        new_window=False,
        actions="New-Window",
        desktop_id=DESKTOP_ID,
        fail_first_action=False,
        launcher_bin: Path | None = None,
    ):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            apps = root / "applications"
            apps.mkdir()
            action_list = [a for a in actions.split(";") if a]
            sections = "".join(
                f"[Desktop Action {act}]\nName=Action {act}\nExec=/usr/bin/true\n"
                for act in action_list
            )
            (apps / desktop_id).write_text(
                "[Desktop Entry]\nType=Application\nName=Test\nExec=/usr/bin/true\n"
                f"Actions={actions};\n{sections}",
                encoding="utf-8",
            )
            if launcher_bin is not None:
                (root / "kanso-launcher").symlink_to(launcher_bin)
            elif result == "eacces":
                bad = root / "kanso-launcher"
                bad.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
                bad.chmod(0o644)
            elif result != "missing":
                (root / "kanso-launcher").symlink_to(self.exe)
            env = dict(
                PATH=tmp,
                HOME=tmp,
                XDG_DATA_HOME=tmp,
                XDG_DATA_DIRS=tmp,
                XDG_RUNTIME_DIR=tmp,
                GIO_USE_VFS="local",
                RESULT=str(result),
            )
            if fail_first_action:
                env["FAIL_FIRST_ACTION"] = "1"
            proc = subprocess.run(
                [self.exe, desktop_id, str(int(new_window))],
                env=env,
                cwd=tmp,
                text=True,
                capture_output=True,
                check=True,
                timeout=5,
            )
            return proc.stdout.splitlines(), proc.stderr

    def test_default_and_new_window_are_exact_argument_vectors(self):
        for desktop_id in (DESKTOP_ID, DASH_DESKTOP_ID):
            args = ["arg launch", "arg --", "arg " + desktop_id]
            out, err = self.launch(0, desktop_id=desktop_id)
            self.assertEqual(out, args)
            self.assertEqual(err, "")
            out, err = self.launch(0, True, "other", desktop_id=desktop_id)
            self.assertEqual(out, args)
            self.assertEqual(err, "")
            for action in ("New-Window", "new-empty-window"):
                out, err = self.launch(0, True, action, desktop_id=desktop_id)
                self.assertEqual(
                    out, ["arg launch", f"arg --action={action}", "arg --", "arg " + desktop_id]
                )
                self.assertEqual(err, "")

    def test_fallback_on_decline_missing_or_unspawnable_launcher(self):
        args = ["arg launch", "arg --", "arg " + DESKTOP_ID]
        out, err = self.launch(3)
        self.assertEqual(out, args + ["local app"])
        self.assertEqual(err, "")

        out, err = self.launch(3, True)
        self.assertEqual(
            out,
            ["arg launch", "arg --action=New-Window", "arg --", "arg " + DESKTOP_ID, "local action New-Window"],
        )
        self.assertEqual(err, "")

        out, err = self.launch("missing")
        self.assertEqual(out, ["local app"])
        self.assertEqual(err, "")

        out, err = self.launch("missing", True)
        self.assertEqual(out, ["local action New-Window"])
        self.assertEqual(err, "")

        # Spawn failures before exec never started an app, so warn and fall back locally.
        out, err = self.launch("eacces")
        self.assertEqual(out, ["local app"])
        self.assertIn("Cannot start kanso-launcher", err)

        out, err = self.launch("eacces", True)
        self.assertEqual(out, ["local action New-Window"])
        self.assertIn("Cannot start kanso-launcher", err)

    def test_declined_and_failed_action_continues_through_launcher(self):
        # Secondary matching new-window action is tried via kanso-launcher.
        out, err = self.launch(
            "decline-first",
            new_window=True,
            actions="New-Window;new-empty-window",
            fail_first_action=True,
        )
        self.assertEqual(
            out,
            [
                "arg launch",
                "arg --action=New-Window",
                "arg --",
                "arg " + DESKTOP_ID,
                "local action failed New-Window",
                "arg launch",
                "arg --action=new-empty-window",
                "arg --",
                "arg " + DESKTOP_ID,
            ],
        )
        self.assertEqual(err, "")

        # Without another matching action, default launch still routes via kanso-launcher.
        out, err = self.launch(
            "decline-first",
            new_window=True,
            actions="New-Window",
            fail_first_action=True,
        )
        self.assertEqual(
            out,
            [
                "arg launch",
                "arg --action=New-Window",
                "arg --",
                "arg " + DESKTOP_ID,
                "local action failed New-Window",
                "arg launch",
                "arg --",
                "arg " + DESKTOP_ID,
            ],
        )
        self.assertEqual(err, "")

        # If kanso-launcher declines both the broken action and default entry, local exec_launch runs.
        out, err = self.launch(
            3,
            new_window=True,
            actions="New-Window",
            fail_first_action=True,
        )
        self.assertEqual(
            out,
            [
                "arg launch",
                "arg --action=New-Window",
                "arg --",
                "arg " + DESKTOP_ID,
                "local action failed New-Window",
                "arg launch",
                "arg --",
                "arg " + DESKTOP_ID,
                "local app",
            ],
        )
        self.assertEqual(err, "")

    def test_uncertain_or_failed_results_never_retry_and_log_warnings(self):
        args = ["arg launch", "arg --", "arg " + DESKTOP_ID]
        for code in (1, 2, 4):
            out, err = self.launch(code)
            self.assertEqual(out, args)
            self.assertIn(f"kanso-launcher failed with status {code}", err)

        out, err = self.launch("signal")
        self.assertEqual(out, args)
        self.assertIn("kanso-launcher terminated without a launch result", err)

    def test_notify_label_and_binary_fallback(self):
        proc = subprocess.run([self.exe, "--check-labels"], text=True, capture_output=True, check=True)
        self.assertEqual(proc.stdout.splitlines(), ["bTestApp/b", "Application"])

        with tempfile.TemporaryDirectory() as tmp:
            tool = Path(tmp) / "mytool"
            tool.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            tool.chmod(0o755)
            proc = subprocess.run(
                [self.exe, "--binary-fallback"],
                env={"PATH": tmp},
                text=True,
                capture_output=True,
                check=True,
            )
            self.assertEqual(proc.stdout.splitlines(), [f"exec_cmd {tool}", "found=1", "missing=0"])

    def test_real_launcher_cli_parses_sfwbar_argv_vectors(self):
        real_cli = find_real_launcher()
        if real_cli is None:
            self.skipTest("kanso-launcher binary not built or installed")
        for desktop_id in (DESKTOP_ID, DASH_DESKTOP_ID):
            out, err = self.launch(0, desktop_id=desktop_id, launcher_bin=real_cli)
            self.assertEqual(out, ["local app"])
            self.assertIn("daemon unavailable", err)
            self.assertNotIn("failed with status", err)

            out, err = self.launch(0, new_window=True, desktop_id=desktop_id, launcher_bin=real_cli)
            self.assertEqual(out, ["local action New-Window"])
            self.assertIn("daemon unavailable", err)
            self.assertNotIn("failed with status", err)


if __name__ == "__main__":
    unittest.main()
