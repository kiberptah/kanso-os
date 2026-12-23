import argparse
import contextlib
import io
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = runpy.run_path(str(Path(__file__).parents[1] / "review-snapshot.py"))


class SnapshotReview(unittest.TestCase):
    def test_dates_and_priority(self):
        for bad in ("2026/02/29", "2026/1/01", "../current"):
            with self.assertRaises(argparse.ArgumentTypeError):
                SCRIPT["archive_date"](bad)
        urls = SCRIPT["servers"]({"KANSO_REPO_URL": "https://local",
                                  "ALA_BASE_URL": "https://archive"}, "2026/12/21")
        self.assertEqual(list(urls), ["core", "kanso", "extra", "multilib"])
        self.assertEqual(urls["kanso"], "https://local")
        self.assertEqual(urls["extra"], "https://archive/2026/12/21/extra/os/x86_64")

    def test_private_database_and_print_only(self):
        output = io.StringIO()
        with tempfile.TemporaryDirectory() as tmp, patch("subprocess.run"), \
                patch("subprocess.check_output") as command, contextlib.redirect_stdout(output):
            command.side_effect = ["linux\nfoo\n", "linux 1\nlocal 1\n",
                                   "core linux 2 1048576\ncore foo 1 0\n"]
            SCRIPT["review"](Path(tmp), {"core": "https://example.org"})
            for call in command.call_args_list:
                args = call.args[0]
                self.assertEqual(args[args.index("--dbpath") + 1], Path(tmp))
                self.assertIn(args[5], ("-Slq", "-Q", "-Sup"))
        self.assertIn("core/foo (new) -> 1", output.getvalue())
        self.assertIn("2 targets, 1.0 MiB", output.getvalue())
        self.assertIn("local 1", output.getvalue())

    def test_missing_repository_stops_review(self):
        with tempfile.TemporaryDirectory() as tmp, patch("subprocess.run"), \
                patch("subprocess.check_output", return_value=""), self.assertRaises(ValueError):
            SCRIPT["review"](Path(tmp), {"core": "https://example.org"})
