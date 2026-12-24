"""Exercise the pointer bridge without touching logind or the installed greeter."""

import configparser
import json
import os
from pathlib import Path
import runpy
import socket
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]


class GreeterInput(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)
        self.base = self.directory / "base.ini"
        self.state = self.directory / "input.ini"
        self.base.write_text((ROOT / "configs/etc/greetd/kanso-wayfire-greeter.ini")
                             .read_text().replace("[input]", "[input]\nxkb_layout = us,ru"))
        self.bridge = runpy.run_path(str(ROOT / "configs/lib/kanso-greeter-input.py"))["receive"].__globals__
        self.bridge.update(BASE=self.base, STATE=self.state)
        self.enterContext(patch.dict(os.environ, XDG_RUNTIME_DIR=tmp.name))

    def send(self, data, active=True):
        client, server = socket.socketpair()
        with client, server, patch.dict(self.bridge, active_user=lambda uid: active and uid == os.getuid()):
            client.sendall(json.dumps(data).encode() + b"\n")
            self.bridge["receive"](server)
            self.assertEqual(client.recv(1), b"1")

    def test_round_trip(self):
        self.assertEqual(self.bridge["render"](), self.base)
        for profile in ("flat", "linear-ramp", "adaptive", "progressive"):
            values = self.bridge["parse"](f"""[input]
mouse_cursor_speed = -0.4
mouse_accel_profile = {profile}
left_handed_mode = true
mouse_natural_scroll = true
natural_scroll = true
touchpad_cursor_speed = 0.7
tap_to_click = false
disable_touchpad_while_mouse = true
[autostart]
greeter = unexpected
""")
            self.send(values)
            merged = configparser.RawConfigParser()
            merged.read(self.bridge["render"]())
            original = configparser.RawConfigParser()
            original.read(self.base)
            self.assertEqual(dict(merged["autostart"]), dict(original["autostart"]))
            self.assertEqual(dict(merged["input"]), dict(original["input"]) | values)
            self.assertEqual(merged["input"]["mouse_accel_profile"], profile)
            self.assertNotIn("disable_touchpad_while_mouse", merged["input"])

    def test_reject_inactive_or_extra_fields_and_sanitize_values(self):
        values = self.bridge["DEFAULTS"].copy()
        with self.assertRaises(ValueError):
            self.send(values, active=False)
        with self.assertRaises(ValueError):
            self.send(values | {"plugins": "other"})
        self.assertFalse(self.state.exists())
        self.send(values | {"mouse_cursor_speed": "nan", "touchpad_cursor_speed": "2",
                            "mouse_accel_profile": "flat\n[autostart]\ngreeter = other",
                            "tap_to_click": "maybe"})
        self.assertEqual(self.bridge["parse"](self.state.read_text()),
                         self.bridge["normalize"](values))
        self.assertNotIn("autostart", self.state.read_text())

    def test_only_active_local_greetd_session(self):
        fields = "Active=yes\nClass=user\nRemote=no\nUser=1001\nService=greetd"
        for change, allowed in (("", True), ("Active=no", False), ("Remote=yes", False),
                                ("User=1002", False), ("Service=login", False)):
            with patch("subprocess.check_output", side_effect=["14", fields + "\n" + change]):
                self.assertEqual(self.bridge["active_user"](1001), allowed)
