"""Exercise the actual Thunar formatter with independent language and region."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class ThunarDateLanguage(unittest.TestCase):
    def test_mixed_locales(self):
        if not all(shutil.which(tool) for tool in ("cc", "pkg-config", "locale")):
            self.skipTest("requires a C compiler, pkg-config and locale")
        locales = subprocess.check_output(["locale", "-a"], text=True).lower().replace("-", "")
        if not all(name in locales for name in ("en_us.utf8", "de_de.utf8")):
            self.skipTest("requires English and German locales")
        flags = subprocess.run(["pkg-config", "--cflags", "--libs", "glib-2.0"],
                               capture_output=True, text=True)
        if flags.returncode:
            self.skipTest("requires GLib headers")

        patch = Path(__file__).resolve().parents[2] / "packages/thunar/date-language.patch"
        additions = "\n".join(line[1:] for line in patch.read_text().splitlines()
                              if line.startswith("+") and not line.startswith("+++"))
        helper = additions.split("static locale_t\n", 1)[1].split("time_str =", 1)[0]
        source = """#include <glib.h>
#include <locale.h>
#include <langinfo.h>
#include <stdio.h>
static locale_t
""" + helper + """
int main(void) {
    if (!setlocale(LC_ALL, "")) return 1;
    GDateTime *dt = g_date_time_new_utc(2026, 12, 24, 17, 8, 9);
    puts(thunar_format_date(dt, "%A"));
    puts(thunar_format_date(dt, "%A at %X"));
    puts(thunar_format_date(dt, "%B %x %%A"));
    puts(thunar_format_date(dt, "%c"));
    puts(g_date_time_format(dt, "%A"));
}
"""
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "dates"
            subprocess.run(["cc", "-x", "c", "-", "-o", exe, *flags.stdout.split()],
                           input=source, text=True, check=True)
            for lang, region, day, month, date, clock, original in (
                ("en_US", "de_DE", "Thursday", "December", "24.12.2026", "17:08:09", "Donnerstag"),
                ("de_DE", "en_US", "Donnerstag", "Dezember", "12/24/2026", "05:08:09 PM", "Thursday"),
            ):
                with self.subTest(lang=lang):
                    env = dict(os.environ, LC_ALL="", LC_MESSAGES=lang + ".UTF-8",
                               LC_TIME=region + ".UTF-8", TZ="UTC")
                    lines = subprocess.check_output([exe], env=env, text=True).splitlines()
                    self.assertEqual(lines[:3], [day, f"{day} at {clock}", f"{month} {date} %A"])
                    self.assertIn(day[:2], lines[3])
                    self.assertIn(clock, lines[3])
                    self.assertEqual(lines[4], original)
