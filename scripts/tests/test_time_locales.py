"""Test the host time locales independently of the live session."""
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2] / "configs"


@unittest.skipUnless(shutil.which("localedef") and Path("/usr/share/i18n/locales/de_DE").exists(),
                     "requires glibc locale sources")
class TimeLocales(unittest.TestCase):
    def test_generated_dates(self):
        helper = runpy.run_path(str(ROOT / "lib/kanso-time-locales.py"))
        generator = (ROOT / "etc/systemd/user-environment-generators/91-kanso-time").read_text()
        installed = subprocess.check_output(["locale", "-a"], text=True).splitlines()
        if not {"en_US.utf8", "de_DE.utf8"}.issubset(installed):
            self.skipTest("requires English and German locales")
        with tempfile.TemporaryDirectory() as tmp:
            generator = generator.replace("/usr/lib/locale/", tmp + "/")
            for display, region, expected in (
                ("en_US", "de_DE", "Thursday December 24.12.2026 17:08:09"),
                ("de_DE", "en_US", "Donnerstag Dezember 12/24/2026 05:08:09 PM"),
            ):
                env = {"LANG": display + ".UTF-8", "LC_TIME": region + ".UTF-8"}
                def select():
                    return subprocess.check_output(["bash", "-c", generator], env=env, text=True).strip()
                self.assertEqual(select(), "")
                helper["compile_time"](Path(tmp), region, display, helper["names"](display + ".utf8"))
                env["LC_TIME"] = select().removeprefix("LC_TIME=")
                self.assertEqual(select(), "LC_TIME=" + env["LC_TIME"])
                output = subprocess.check_output(
                    ["date", "-d", "2026-12-24 17:08:09", "+%A %B %x %X"],
                    env=dict(env, LANG="C.UTF-8", LOCPATH=tmp, TZ="UTC"), text=True,
                )
                self.assertEqual(output.strip(), expected)
