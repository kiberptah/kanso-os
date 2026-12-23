#!/usr/bin/env python3
"""Exercise the session logger without a GPU or live state."""

import json
from pathlib import Path
import runpy
import tempfile
import unittest

logger = runpy.run_path(Path(__file__).resolve().parents[2] / "configs/bin/kanso-vram-log")


class VramTest(unittest.TestCase):
    def test_processes(self):
        reading = logger["sample"]("""<nvidia_smi_log><gpu id="a"><fb_memory_usage>
          <total>100 MiB</total><used>92 MiB</used></fb_memory_usage><processes>
          <process_info><pid>99999999</pid><type>G</type><used_memory>N/A</used_memory>
          <process_name>app --private</process_name></process_info>
          <process_info><pid>99999998</pid><type>C+G</type><used_memory>70 MiB</used_memory>
          </process_info></processes></gpu></nvidia_smi_log>""")
        self.assertNotIn("private", json.dumps(reading))
        self.assertEqual([p["used_mib"] for p in reading["gpus"][0]["processes"]], [70, None])

    def test_crossings(self):
        with tempfile.TemporaryDirectory() as root:
            recorder = logger["Recorder"](Path(root))
            for i, pair in enumerate([(89, 0)] * 5 + [(90, 0), (98, 0), (98, 90), (89, 91), (91, 92)]):
                recorder.record(dict(time=i, gpus=[
                    dict(device=d, total_mib=100, used_mib=used) for d, used in zip("ab", pair)]))
            events = [json.loads(line) for line in (Path(root) / "pressure.jsonl").read_text().splitlines()]
            self.assertEqual([e["trigger"] for e in events], [["a"], ["b"], ["a"]])
            self.assertEqual([r["time"] for r in events[0]["before"]], [1, 2, 3, 4])
            self.assertEqual(events[0]["current"]["time"], 5)

    def test_rotation(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "usage"
            for i in range(5):
                logger["append"](path, i, 2, 2)
            self.assertEqual(sorted(p.read_text().strip() for p in Path(root).iterdir()), ["2", "3", "4"])


if __name__ == "__main__":
    unittest.main()
