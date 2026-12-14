#!/usr/bin/env python3
"""Compile the taskbar launch path against GIO and a disposable launcher."""

from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


PACKAGE = Path(__file__).resolve().parents[2] / "packages" / "sfwbar"
DESKTOP_ID = "org.example.Test app;literal.desktop"

HARNESS = r"""
#include <gio/gdesktopappinfo.h>
#include <signal.h>

static gboolean released;
static void release ( gpointer data, GObject *obj ) { released = TRUE; }
static GDesktopAppInfo *app_info_desktop_resolve ( const gchar *app_id,
    const gchar *desktop_id )
{
  GDesktopAppInfo *app = g_desktop_app_info_new(desktop_id);
  g_assert_nonnull(app);
  g_object_weak_ref(G_OBJECT(app), release, NULL);
  return app;
}

static void exec_cmd ( const gchar *cmd ) { g_error("unexpected binary fallback"); }
static void exec_launch ( GDesktopAppInfo *app ) { g_print("local app\n"); }
static gboolean app_info_launch_desktop_action ( GDesktopAppInfo *app,
    const gchar *action )
{
  g_print("local action %s\n", action);
  return TRUE;
}

/* LAUNCH_CODE */

int main ( int argc, char **argv )
{
  if(g_str_equal(argv[1], "launch"))
  {
    /* A synchronous wait in the taskbar would deadlock this handshake. */
    for(int i=0; i<1000 && !g_file_test("returned", G_FILE_TEST_EXISTS); i++)
      g_usleep(1000);
    if(!g_file_test("returned", G_FILE_TEST_EXISTS))
      return 127;
    for(int i=1; i<argc; i++)
      g_print("arg %s\n", argv[i]);
    if(g_str_equal(g_getenv("RESULT"), "signal"))
      raise(SIGTERM);
    return atoi(g_getenv("RESULT"));
  }
  g_assert_true(app_info_launch_app("different-app-id", argv[1], atoi(argv[2])));
  g_assert_true(g_file_set_contents("returned", "", 0, NULL));
  while(!released)
    g_main_context_iteration(NULL, TRUE);
  return 0;
}
"""


class TestTaskbarLaunch(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not shutil.which("cc") or not shutil.which("pkg-config"):
            raise unittest.SkipTest("requires cc and pkg-config")
        flags = subprocess.run(["pkg-config", "--cflags", "--libs", "gio-unix-2.0"],
                               capture_output=True, text=True)
        if flags.returncode:
            raise unittest.SkipTest("requires gio-unix-2.0")
        build = tempfile.TemporaryDirectory()
        cls.addClassCleanup(build.cleanup)
        cls.exe = Path(build.name) / "taskbar-test"
        # Compile the actual new helper and its entire app_info_launch_app caller.
        diff = (PACKAGE / "taskbar-launch.patch").read_text().splitlines()
        code = "\n".join(line[1:] for line in diff[diff.index("+typedef struct {"):]
                         if not line.startswith("-"))
        subprocess.run(["cc", "-Wall", "-Werror", "-x", "c", "-", "-o", cls.exe,
                        *flags.stdout.split()], input=HARNESS.replace("/* LAUNCH_CODE */", code),
                       text=True, check=True)

    def launch(self, result, new_window=False, action="New-Window"):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            apps = root / "applications"
            apps.mkdir()
            (apps / DESKTOP_ID).write_text(
                "[Desktop Entry]\nType=Application\nName=Test\nExec=/usr/bin/true\n"
                f"Actions={action};\n[Desktop Action {action}]\nName=Action\nExec=/usr/bin/true\n"
            )
            if result != "missing":
                (root / "kanso-launcher").symlink_to(self.exe)
            env = dict(PATH=tmp, HOME=tmp, XDG_DATA_HOME=tmp, XDG_DATA_DIRS=tmp,
                       XDG_RUNTIME_DIR=tmp, GIO_USE_VFS="local", RESULT=str(result))
            proc = subprocess.run([self.exe, DESKTOP_ID, str(int(new_window))],
                                  env=env, cwd=tmp, text=True, capture_output=True,
                                  check=True, timeout=5)
            return proc.stdout.splitlines()

    def test_default_and_new_window_are_exact_argument_vectors(self):
        args = ["arg launch", "arg " + DESKTOP_ID]
        self.assertEqual(self.launch(0), args)
        self.assertEqual(self.launch(0, True, "other"), args)
        for action in ("New-Window", "new-empty-window"):
            self.assertEqual(self.launch(0, True, action), args + ["arg --action", "arg " + action])

    def test_only_decline_or_missing_launcher_falls_back(self):
        args = ["arg launch", "arg " + DESKTOP_ID]
        self.assertEqual(self.launch(3), args + ["local app"])
        self.assertEqual(self.launch(3, True), args + ["arg --action", "arg New-Window",
                                                      "local action New-Window"])
        self.assertEqual(self.launch("missing"), ["local app"])
        self.assertEqual(self.launch("missing", True), ["local action New-Window"])
        for result in (1, 2, "signal"):
            self.assertEqual(self.launch(result), args)


if __name__ == "__main__":
    unittest.main()
