"""Keep the launcher's restart exclusions at least as strict as kanso-kill-app."""
from pathlib import Path
import re
import runpy
import unittest


ROOT = Path(__file__).resolve().parents[2]


class LauncherRestartTest(unittest.TestCase):
    def test_protected_process_parity(self):
        helper = runpy.run_path(str(ROOT / "configs/bin/kanso-kill-app"))
        source = (ROOT / "apps/kanso-launcher/crates/kanso-launcher-core/src/restart.rs").read_text()
        names = source.split("const PROTECTED_PROCESS_NAMES:", 1)[1].split("];", 1)[0]
        protected = set(re.findall(r'"([^"]+)"', names))
        self.assertEqual(helper["PROTECTED_PROCESS_NAMES"] - protected, set())


if __name__ == "__main__":
    unittest.main()
