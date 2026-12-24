#!/usr/bin/python -I
"""Share only pointer preferences with the next local Wayfire greeter."""

import configparser
import io
import json
import math
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile

SOCKET = "/run/kanso-greeter-input.sock"
STATE = Path("/var/lib/kanso-greeter-input/input.ini")
BASE = Path("/etc/greetd/kanso-wayfire-greeter.ini")
DEFAULTS = {
    "mouse_cursor_speed": "0.10",
    "mouse_accel_profile": "flat",
    "mouse_natural_scroll": "false",
    "left_handed_mode": "false",
    "touchpad_cursor_speed": "0",
    "tap_to_click": "true",
    "natural_scroll": "false",
}


def normalize(values):
    result = DEFAULTS.copy()
    for key in result:
        value = values.get(key, "").strip().lower()
        if key.endswith("_speed"):
            try:
                speed = float(value)
            except ValueError:
                continue
            if math.isfinite(speed) and -1 <= speed <= 1:
                result[key] = str(speed)
        elif key == "mouse_accel_profile":
            if value in ("flat", "adaptive", "linear-ramp", "progressive"):
                result[key] = value
        elif value in ("true", "false"):
            result[key] = value
    return result


def parse(text):
    # Preserve command values containing %, and ignore unrelated sections.
    parser = configparser.ConfigParser(interpolation=None, strict=False, delimiters=("=",))
    parser.read_string(text)
    return normalize(parser["input"] if "input" in parser else {})


def write_atomic(path, text):
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as tmp:
        try:
            tmp.write(text)
            tmp.flush()
            os.fsync(tmp.fileno())
            os.replace(tmp.name, path)
        finally:
            Path(tmp.name).unlink(missing_ok=True)


def publish():
    config = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    try:
        values = parse((config / "wayfire.ini").read_text())
    except (FileNotFoundError, configparser.Error, UnicodeError):
        values = DEFAULTS
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(3)
        client.connect(SOCKET)
        client.sendall(json.dumps(values).encode() + b"\n")
        if client.recv(1) != b"1":
            raise ValueError("greeter input update declined")


def active_user(uid):
    def loginctl(*args):
        return subprocess.check_output(
            ["loginctl", *args], text=True, timeout=2
        ).strip()

    session = loginctl("show-seat", "seat0", "-p", "ActiveSession", "--value")
    if not session or uid < 1000:
        return False
    fields = dict(line.split("=", 1) for line in loginctl(
        "show-session", session, "-p", "User", "-p", "Active", "-p", "Remote",
        "-p", "Class", "-p", "Service",
    ).splitlines())
    return fields == dict(User=str(uid), Active="yes", Remote="no", Class="user", Service="greetd")


def receive(conn):
    conn.settimeout(2)
    creds = conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("iII"))
    _, uid, _ = struct.unpack("iII", creds)
    with conn.makefile("rb") as stream:
        line = stream.readline(512)
    if not line.endswith(b"\n"):
        raise ValueError("invalid message size")
    values = json.loads(line)
    if (not isinstance(values, dict) or values.keys() != DEFAULTS.keys()
            or not all(isinstance(v, str) for v in values.values()) or not active_user(uid)):
        raise ValueError("invalid pointer settings or inactive sender")
    body = "".join(f"{key} = {value}\n" for key, value in normalize(values).items())
    snapshot = "[input]\n" + body
    if not STATE.exists() or STATE.read_bytes() != snapshot.encode():
        write_atomic(STATE, snapshot)
    conn.sendall(b"1")


def render():
    if not STATE.exists():
        return BASE
    values = parse(STATE.read_text())
    parser = configparser.RawConfigParser(delimiters=("=",))
    parser.optionxform = str
    parser.read_string(BASE.read_text())
    parser["input"].update(values)
    output = Path(os.environ["XDG_RUNTIME_DIR"]) / "kanso-wayfire-greeter.ini"
    buffer = io.StringIO()
    parser.write(buffer)
    write_atomic(output, buffer.getvalue())
    return output


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["publish"]:
            publish()
        elif sys.argv[1:] == ["receive"]:
            with socket.socket(fileno=0) as connection:
                receive(connection)
        elif sys.argv[1:] == ["render"]:
            print(render())
        else:
            sys.exit("expected publish, receive or render")
    except (OSError, ValueError, KeyError, configparser.Error, subprocess.SubprocessError) as exc:
        sys.exit(f"kanso-greeter-input: {exc}")
