"""Offline release checks. Never access the live system bus, boot a guest or push a ref."""
from pathlib import Path
import runpy
import shutil
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
with patch.object(sys, "path", [str(ROOT / "scripts"), *sys.path]):
    audit = runpy.run_path(str(ROOT / "scripts/ai-audit.py"))
    cut = runpy.run_path(str(ROOT / "scripts/cut-release.py"))
    import release_vm


class Audit(unittest.TestCase):
    def test_advisory_thresholds(self):
        plan = {"installed": {"a": "1-1", "b": "1-2", "c": "2-1"},
                "targets": [{"name": "a", "version": "1-2"}]}
        group = dict(name="AVG-1", packages=["a", "b", "c", "d"], severity="High",
                     fixed="1-2", issues=["CVE-1"])
        found = audit["advisories"]([group], plan)
        self.assertEqual([("a", True)], [(m["name"], m["covered"]) for m in found])
        group["fixed"] = None
        self.assertFalse(any(m["covered"] for m in audit["advisories"]([group], plan)))
        with self.assertRaises(ValueError):
            audit["advisories"]([], plan)

    def test_news_window(self):
        xml = b"""<rss><channel><item><pubDate>Tue, 08 Dec 2026 15:42:33 +0000</pubDate>
        <title>Intervention</title><link>https://example.org/</link></item></channel></rss>"""
        self.assertEqual(audit["news_since"](xml, "2026/12/08")[0]["title"], "Intervention")
        self.assertFalse(audit["news_since"](xml, "2026/12/09"))
        with self.assertRaises(ValueError):
            audit["news_since"]("<rss/>", "2026/01/01")

    def test_timer_does_not_build(self):
        service = (ROOT / "release/kanso-release-check.service").read_text()
        self.assertEqual([line for line in service.splitlines() if line.startswith("Exec")],
                         ['ExecStart=/usr/bin/python3 "@ROOT@/scripts/ai-audit.py"'])


class Release(unittest.TestCase):
    def test_bump_and_pin(self):
        self.assertEqual(cut["bump"]("pkgrel=1.99\n"), "pkgrel=1.100\n")
        with self.assertRaises(ValueError):
            cut["bump"]("pkgrel=unknown")
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp)
            for item in ("snapshot.env", "archiso/profiledef.sh", "archiso/airootfs/etc/os-release",
                         "packages/kanso-mirrorlist/PKGBUILD", "packages/wayfire/PKGBUILD"):
                (src / item).parent.mkdir(exist_ok=True, parents=True)
                shutil.copyfile(ROOT / item, src / item)
            pin = cut["review"]["settings_from"](src)["SNAPSHOT_DATE"]
            with self.assertRaises(ValueError):
                cut["prepare"](src, pin, pin)
            cut["prepare"](src, pin, "2099/12/31")
            self.assertEqual(cut["review"]["settings_from"](src)["SNAPSHOT_DATE"], "2099/12/31")
            self.assertIn("pkgver=2099.12.31", (src / "packages/kanso-mirrorlist/PKGBUILD").read_text())

    def test_matrix_and_missing_evidence(self):
        with tempfile.TemporaryDirectory() as tmp:
            logs = Path(tmp)
            for mode, fs in release_vm.CASES:
                for step in release_vm.steps(mode):
                    log = logs / f"{mode}-{fs}-{step}.log"
                    log.write_text(f"KANSO-PASS {step} " + "a" * 32 + "\n")
            self.assertEqual(len(cut["evidence"](logs)), 18)
            log.write_text("failed\n")
            with self.assertRaises(ValueError):
                cut["evidence"](logs)

    def test_changed_artifacts_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            cut["write"](work / "build.json", dict(pin="old", candidate="new", base="commit",
                                                  iso_sha256="original"))
            with patch.dict(cut["verify"].__globals__, inventory=lambda _: dict(iso_sha256="changed")):
                with self.assertRaisesRegex(ValueError, "artifact mismatch"):
                    cut["verify"](work, "new", "old", "commit")
                with self.assertRaisesRegex(ValueError, "source changed"):
                    cut["verify"](work, "new", "old", "different")

    def test_failed_retest_revokes_pass(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            proof = work / "passed.json"
            proof.touch()
            with self.assertRaises(FileNotFoundError):
                cut["test"](work, "candidate", "pin", "base")
            self.assertFalse(proof.exists())
