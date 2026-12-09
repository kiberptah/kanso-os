#!/usr/bin/env python3
"""Unit tests for configs/lib/kanso-locale-helper option-injection & atomic write guards."""

from __future__ import annotations

import os
import re
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
LOCALE_HELPER = REPO_ROOT / "configs" / "lib" / "kanso-locale-helper"


class TestKansoLocaleHelper(unittest.TestCase):
    def _run_helper(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["bash", str(LOCALE_HELPER), *args],
            capture_output=True,
            text=True,
            check=False,
        )

    def test_rejects_leading_dash_locale_injection(self) -> None:
        for bad_args in (
            ("generate", "-een_US.UTF-8"),
            ("generate", "--help"),
            ("apply-system", "--locale=LANG=-een_US.UTF-8"),
            ("apply-system", "--locale=LC_TIME=-fde_DE.UTF-8"),
        ):
            proc = self._run_helper(*bad_args)
            self.assertNotEqual(proc.returncode, 0, msg=f"Expected failure for {bad_args}")
            self.assertIn("unsupported UTF-8 locale", proc.stderr)

    def test_rejects_leading_dash_xkb_injection(self) -> None:
        cases = (
            ("--xkb-layout=-us", "invalid xkb_layout"),
            ("--xkb-layout=-", "invalid xkb_layout"),
            ("--xkb-variant=-intl", "invalid xkb_variant"),
            ("--xkb-variant=,-intl", "invalid xkb_variant"),
            ("--xkb-options=-grp:alt_shift_toggle", "invalid xkb_options"),
            ("--xkb-options=--host=evil", "invalid xkb_options"),
        )
        for flag, expected_err in cases:
            proc = self._run_helper("apply-system", flag)
            self.assertNotEqual(proc.returncode, 0, msg=f"Expected failure for {flag}")
            self.assertIn(expected_err, proc.stderr)

    def test_allows_multi_layout_leading_comma_xkb_variants(self) -> None:
        for variant in (",phonetic", ",phonetic,,azerty"):
            proc = self._run_helper("apply-system", f"--xkb-variant={variant}")
            self.assertEqual(proc.returncode, 0, msg=f"Expected success for {variant}: {proc.stderr}")

    def test_all_grep_and_localectl_calls_use_option_terminator(self) -> None:
        text = LOCALE_HELPER.read_text(encoding="utf-8")
        grep_calls = re.findall(r"\bgrep\s+[^\n|;]+", text)
        self.assertGreaterEqual(len(grep_calls), 5)
        for call in grep_calls:
            self.assertIn(" -- ", call, f"grep call missing `--`: {call}")

        self.assertIn('localectl set-locale -- "${locale_args[@]}"', text)
        self.assertIn('localectl set-x11-keymap -- "${xkb_layout}" "" "${xkb_variant}" "${xkb_options}"', text)
        self.assertIn("tempfile.mkstemp", text)
        self.assertIn("os.replace", text)

    def test_sandboxed_apply_system_updates_files_atomically_and_passes_double_dash(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            supported = tmp_path / "SUPPORTED"
            supported.write_text("en_US.UTF-8 UTF-8\nde_DE.UTF-8 UTF-8\n", encoding="utf-8")

            locale_gen = tmp_path / "locale.gen"
            locale_gen.write_text("#en_US.UTF-8 UTF-8  \n", encoding="utf-8")
            locale_gen.chmod(0o644)

            greeter_ini = tmp_path / "kanso-wayfire-greeter.ini"
            greeter_ini.write_text("[core]\nplugins = animate\n\n[input]\nxkb_layout = us\n", encoding="utf-8")
            greeter_ini.chmod(0o644)

            bin_dir = tmp_path / "bin"
            bin_dir.mkdir()
            calls_log = tmp_path / "calls.log"

            mock_localectl = bin_dir / "localectl"
            mock_localectl.write_text(
                f"#!/usr/bin/env bash\nprintf 'localectl %s\\n' \"$*\" >> {str(calls_log)!r}\n",
                encoding="utf-8",
            )
            mock_localectl.chmod(0o755)

            mock_locale_gen = bin_dir / "locale-gen"
            mock_locale_gen.write_text(
                f"#!/usr/bin/env bash\nprintf 'locale-gen\\n' >> {str(calls_log)!r}\n",
                encoding="utf-8",
            )
            mock_locale_gen.chmod(0o755)

            mock_locale = bin_dir / "locale"
            mock_locale.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
            mock_locale.chmod(0o755)

            sandbox_helper = tmp_path / "kanso-locale-helper"
            helper_text = LOCALE_HELPER.read_text(encoding="utf-8")
            helper_text = helper_text.replace('SUPPORTED_FILE="/usr/share/i18n/SUPPORTED"', f'SUPPORTED_FILE="{supported}"')
            helper_text = helper_text.replace('LOCALE_GEN_FILE="/etc/locale.gen"', f'LOCALE_GEN_FILE="{locale_gen}"')
            helper_text = helper_text.replace('GREETER_INI="/etc/greetd/kanso-wayfire-greeter.ini"', f'GREETER_INI="{greeter_ini}"')
            sandbox_helper.write_text(helper_text, encoding="utf-8")
            sandbox_helper.chmod(0o755)

            env = dict(os.environ)
            env["PATH"] = f"{bin_dir}:{env.get('PATH', '')}"

            proc = subprocess.run(
                [
                    "bash",
                    str(sandbox_helper),
                    "apply-system",
                    "--locale=LANG=en_US.UTF-8",
                    "--locale=LC_TIME=de_DE.UTF-8",
                    "--xkb-layout=de",
                    "--xkb-variant=nodeadkeys",
                    "--xkb-options=grp:alt_shift_toggle",
                ],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=proc.stderr)

            gen_text = locale_gen.read_text(encoding="utf-8")
            self.assertIn("en_US.UTF-8 UTF-8\n", gen_text)
            self.assertIn("de_DE.UTF-8 UTF-8\n", gen_text)
            self.assertEqual(stat.S_IMODE(locale_gen.stat().st_mode), 0o644)

            greeter_text = greeter_ini.read_text(encoding="utf-8")
            self.assertIn("xkb_layout = de\n", greeter_text)
            self.assertIn("xkb_variant = nodeadkeys\n", greeter_text)
            self.assertIn("xkb_options = grp:alt_shift_toggle\n", greeter_text)
            self.assertEqual(stat.S_IMODE(greeter_ini.stat().st_mode), 0o644)

            logged = calls_log.read_text(encoding="utf-8")
            self.assertIn("localectl set-locale -- LANG=en_US.UTF-8 LC_TIME=de_DE.UTF-8", logged)
            self.assertIn("localectl set-x11-keymap -- de  nodeadkeys grp:alt_shift_toggle", logged)


if __name__ == "__main__":
    unittest.main()
