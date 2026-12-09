#!/usr/bin/env python3
"""Compile-and-run tests for the sfwbar pinned.conf / tray-order.conf field sanitizers.

The C functions are extracted verbatim from the patch text (the patches are not
modified) and linked into a tiny GLib harness.
"""

from __future__ import annotations

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
SFWBAR = REPO_ROOT / "packages" / "sfwbar"

SANITIZERS = (
    ("taskbar-menu-pins.patch", "taskbar_pin_sanitize_field"),
    ("tray-dnd.patch", "tray_order_sanitize_key"),
)

HARNESS = r"""
#include <glib.h>
#include <stdio.h>
#include <string.h>

%(function)s

static void emit ( const gchar *res )
{
  const guchar *p;

  if(!res)
  {
    printf("NULL\n");
    return;
  }
  printf("=");
  for(p = (const guchar *)res; *p; p++)
    printf("%%02x", *p);
  printf("\n");
}

int main ( int argc, char **argv )
{
  int i;
  gchar *res;

  res = %(name)s(NULL);
  emit(res);
  g_free(res);
  for(i = 1; i < argc; i++)
  {
    res = %(name)s(argv[i]);
    emit(res);
    g_free(res);
  }
  return 0;
}
"""

# (input, expected output or None when the entry must be rejected)
CASES: tuple[tuple[str, str | None], ...] = (
    ("firefox", "firefox"),
    ("org.mozilla.firefox.desktop", "org.mozilla.firefox.desktop"),
    ("chrome-abcdef-Default", "chrome-abcdef-Default"),
    ("приложение", "приложение"),
    ("a\tb\rc\nd", "a b c d"),
    ("evil\nid=injected", "evil id=injected"),
    ("  spaced id \n", "spaced id"),
    ("\tleading-tab", "leading-tab"),
    ("trailing-crlf\r\n", "trailing-crlf"),
    ("a#b", "a#b"),
    ("", None),
    ("\t\r\n ", None),
    ("#comment", None),
    ("  #indented-comment", None),
    ("\n#after-newline", None),
)


def extract_c_function(patch_text: str, name: str) -> str:
    """Return the added C function `name` (header through closing brace) from a unified diff."""
    lines = patch_text.splitlines()
    start = None
    for idx, line in enumerate(lines):
        if line.startswith("+") and f"{name} (" in line and "static" in line and not line.rstrip().endswith(";"):
            start = idx
            break
    if start is None:
        raise AssertionError(f"{name} definition not found in patch")
    body: list[str] = []
    for line in lines[start:]:
        if not line.startswith("+"):
            raise AssertionError(f"{name} definition is not a contiguous added hunk")
        body.append(line[1:])
        if line == "+}":
            return "\n".join(body) + "\n"
    raise AssertionError(f"{name} has no closing brace")


def _glib_flags() -> list[str] | None:
    if shutil.which("cc") is None or shutil.which("pkg-config") is None:
        return None
    proc = subprocess.run(
        ["pkg-config", "--cflags", "--libs", "glib-2.0"], capture_output=True, text=True, check=False
    )
    if proc.returncode != 0:
        return None
    return proc.stdout.split()


GLIB_FLAGS = _glib_flags()


class TestSanitizerExtraction(unittest.TestCase):
    def test_both_sanitizers_are_present_and_wired_into_save(self) -> None:
        for patch_name, func in SANITIZERS:
            text = (SFWBAR / patch_name).read_text(encoding="utf-8")
            src = extract_c_function(text, func)
            self.assertIn("g_strstrip", src)
            self.assertGreaterEqual(text.count(f"{func}("), 1, msg=f"{func} is never called in {patch_name}")


@unittest.skipIf(GLIB_FLAGS is None, "cc or glib-2.0 pkg-config unavailable")
class TestSfwbarSanitizersCompiled(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.tmp = Path(self._tmp.name)

    def _build(self, patch_name: str, func: str) -> Path:
        text = (SFWBAR / patch_name).read_text(encoding="utf-8")
        src = self.tmp / f"{func}.c"
        src.write_text(HARNESS % {"function": extract_c_function(text, func), "name": func}, encoding="utf-8")
        exe = self.tmp / func
        assert GLIB_FLAGS is not None
        proc = subprocess.run(
            ["cc", "-std=gnu11", "-Wall", "-Werror", "-O1", "-o", str(exe), str(src), *GLIB_FLAGS],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, msg=f"compile failed for {func}:\n{proc.stderr}")
        return exe

    def _run_cases(self, exe: Path) -> list[str | None]:
        proc = subprocess.run(
            [str(exe), *[inp for inp, _ in CASES]], capture_output=True, text=True, check=False, timeout=10
        )
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        out: list[str | None] = []
        for line in proc.stdout.splitlines():
            out.append(None if line == "NULL" else bytes.fromhex(line[1:]).decode("utf-8"))
        return out

    def test_sanitizers_normalize_and_reject_like_the_loaders(self) -> None:
        for patch_name, func in SANITIZERS:
            with self.subTest(func=func):
                results = self._run_cases(self._build(patch_name, func))
                self.assertEqual(len(results), len(CASES) + 1)
                self.assertIsNone(results[0], msg="NULL input must be rejected")
                for (inp, expected), got in zip(CASES, results[1:]):
                    self.assertEqual(got, expected, msg=f"{func}({inp!r})")
                    if got is not None:
                        self.assertFalse(any(c in got for c in "\t\r\n"))
                        self.assertEqual(got, got.strip())
                        self.assertFalse(got.startswith("#"))


if __name__ == "__main__":
    unittest.main()
