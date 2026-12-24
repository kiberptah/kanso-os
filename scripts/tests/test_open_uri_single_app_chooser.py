#!/usr/bin/env python3
"""Verify xdg-desktop-portal limits OpenURI AppChooser to one active dialog.

Run inside an isolated session:
  scripts/run-isolated-session.py -- python3 scripts/tests/test_open_uri_single_app_chooser.py [PATH_TO_XDP]
"""

from __future__ import annotations

from contextlib import contextmanager
import os
from pathlib import Path
import re
import subprocess
import sys
import time

from gi.repository import Gio, GLib

APP_CHOOSER_XML = """
<node>
  <interface name="org.freedesktop.impl.portal.AppChooser">
    <method name="ChooseApplication">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="parent_window" direction="in"/>
      <arg type="as" name="choices" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
    <method name="UpdateChoices">
      <arg type="o" name="handle" direction="in"/>
      <arg type="as" name="choices" direction="in"/>
    </method>
  </interface>
</node>
"""

REQUEST_XML = """
<node>
  <interface name="org.freedesktop.impl.portal.Request">
    <method name="Close"/>
  </interface>
</node>
"""

BACKEND_NAME = "org.freedesktop.impl.portal.desktop.kansotest"
PORTAL_PATH = "/org/freedesktop/portal/desktop"


class FakeAppChooserBackend:
    def __init__(self, conn: Gio.DBusConnection) -> None:
        self.conn = conn
        self.active: dict[str, tuple[Gio.DBusMethodInvocation, int]] = {}
        self.closed_handles: list[str] = []
        self.opened_handles: list[str] = []
        self.max_concurrent = 0

        self._app_chooser_info = Gio.DBusNodeInfo.new_for_xml(APP_CHOOSER_XML).interfaces[0]
        self._request_info = Gio.DBusNodeInfo.new_for_xml(REQUEST_XML).interfaces[0]
        self._reg_id = self.conn.register_object(
            PORTAL_PATH,
            self._app_chooser_info,
            self._on_app_chooser_call,
            None,
            None,
        )
        self._owner_id = Gio.bus_own_name_on_connection(
            self.conn,
            BACKEND_NAME,
            Gio.BusNameOwnerFlags.NONE,
            None,
            None,
        )

    def close_all(self) -> None:
        for handle in list(self.active):
            self._complete(handle, 1)
        Gio.bus_unown_name(self._owner_id)
        self.conn.unregister_object(self._reg_id)

    def _complete(self, handle: str, response: int) -> None:
        entry = self.active.pop(handle, None)
        if entry is None:
            return
        invocation, req_reg_id = entry
        self.conn.unregister_object(req_reg_id)
        invocation.return_value(GLib.Variant("(ua{sv})", (response, {})))

    def _on_app_chooser_call(
        self,
        _conn: Gio.DBusConnection,
        _sender: str,
        _object_path: str,
        _interface_name: str,
        method_name: str,
        parameters: GLib.Variant,
        invocation: Gio.DBusMethodInvocation,
    ) -> None:
        if method_name == "UpdateChoices":
            invocation.return_value(None)
            return
        if method_name != "ChooseApplication":
            invocation.return_dbus_error(
                "org.freedesktop.DBus.Error.UnknownMethod",
                f"Unknown method {method_name}",
            )
            return

        handle = parameters.unpack()[0]
        req_reg_id = self.conn.register_object(
            handle,
            self._request_info,
            self._on_request_call,
            None,
            None,
        )
        self.active[handle] = (invocation, req_reg_id)
        self.opened_handles.append(handle)
        if len(self.active) > self.max_concurrent:
            self.max_concurrent = len(self.active)

    def _on_request_call(
        self,
        _conn: Gio.DBusConnection,
        _sender: str,
        object_path: str,
        _interface_name: str,
        method_name: str,
        _parameters: GLib.Variant,
        invocation: Gio.DBusMethodInvocation,
    ) -> None:
        if method_name != "Close":
            invocation.return_dbus_error(
                "org.freedesktop.DBus.Error.UnknownMethod",
                f"Unknown method {method_name}",
            )
            return
        self.closed_handles.append(object_path)
        self._complete(object_path, 2)
        invocation.return_value(None)


def pump_until(predicate, timeout: float = 4.0, desc: str = "") -> None:
    ctx = GLib.MainContext.default()
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        ctx.iteration(False)
        time.sleep(0.005)
    raise AssertionError(f"Timed out waiting for condition: {desc}")


@contextmanager
def portal_process(binary: Path, env: dict[str, str]):
    proc = subprocess.Popen([str(binary)], env=env)
    try:
        yield proc
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def call_open_file(conn: Gio.DBusConnection, path: Path, token: str) -> str:
    fd = os.open(path, os.O_RDONLY)
    try:
        fd_list = Gio.UnixFDList.new()
        idx = fd_list.append(fd)
    finally:
        os.close(fd)

    result, _out_fds = conn.call_with_unix_fd_list_sync(
        "org.freedesktop.portal.Desktop",
        PORTAL_PATH,
        "org.freedesktop.portal.OpenURI",
        "OpenFile",
        GLib.Variant(
            "(sha{sv})",
            (
                "",
                idx,
                {
                    "ask": GLib.Variant("b", True),
                    "handle_token": GLib.Variant("s", token),
                },
            ),
        ),
        GLib.VariantType("(o)"),
        Gio.DBusCallFlags.NONE,
        5000,
        fd_list,
        None,
    )
    return result.unpack()[0]


def exercise(xdp_binary: Path) -> None:
    runtime = Path(os.environ["XDG_RUNTIME_DIR"]).resolve()
    if (
        str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION")
        or not re.fullmatch(r"/tmp/kanso-test-[^/]+/run", str(runtime))
    ):
        raise RuntimeError("run this test inside scripts/run-isolated-session.py")

    portal_dir = runtime.parent / "portals"
    portal_dir.mkdir(parents=True, exist_ok=True)
    (portal_dir / "kansotest.portal").write_text(
        "[portal]\n"
        f"DBusName={BACKEND_NAME}\n"
        "Interfaces=org.freedesktop.impl.portal.AppChooser;\n"
        "UseIn=kansotest;\n",
        encoding="utf-8",
    )

    config_home = Path(os.environ["XDG_CONFIG_HOME"])
    xdg_portal_cfg = config_home / "xdg-desktop-portal"
    xdg_portal_cfg.mkdir(parents=True, exist_ok=True)
    (xdg_portal_cfg / "portals.conf").write_text(
        "[preferred]\n"
        "default=kansotest\n"
        "org.freedesktop.impl.portal.AppChooser=kansotest\n",
        encoding="utf-8",
    )

    sample_a = runtime.parent / "doc-a.pdf"
    sample_b = runtime.parent / "doc-b.pdf"
    sample_a.write_bytes(b"%PDF-1.4\n%test-a\n")
    sample_b.write_bytes(b"%PDF-1.4\n%test-b\n")

    conn = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    responses: dict[str, int] = {}

    def on_response(
        _conn: Gio.DBusConnection,
        _sender: str,
        object_path: str,
        _interface_name: str,
        _signal_name: str,
        parameters: GLib.Variant,
    ) -> None:
        responses[object_path] = parameters.unpack()[0]

    sub_id = conn.signal_subscribe(
        "org.freedesktop.portal.Desktop",
        "org.freedesktop.portal.Request",
        "Response",
        None,
        None,
        Gio.DBusSignalFlags.NONE,
        on_response,
    )

    backend = FakeAppChooserBackend(conn)
    pump_until(
        lambda: conn.call_sync(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            GLib.Variant("(s)", (BACKEND_NAME,)),
            GLib.VariantType("(b)"),
            Gio.DBusCallFlags.NONE,
            2000,
            None,
        ).unpack()[0]
    )

    env = os.environ.copy()
    env["XDG_CURRENT_DESKTOP"] = "kansotest"
    env["XDG_DESKTOP_PORTAL_DIR"] = str(portal_dir)

    try:
        with portal_process(xdp_binary, env) as proc:
            pump_until(
                lambda: proc.poll() is None
                and conn.call_sync(
                    "org.freedesktop.DBus",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "NameHasOwner",
                    GLib.Variant("(s)", ("org.freedesktop.portal.Desktop",)),
                    GLib.VariantType("(b)"),
                    Gio.DBusCallFlags.NONE,
                    2000,
                    None,
                ).unpack()[0],
                timeout=6.0,
            )

            # 1. Duplicate click on the same file keeps the existing chooser open
            #    without closing/reopening (prevents flicker and parent-window jumps).
            h1 = call_open_file(conn, sample_a, "req1")
            pump_until(lambda: h1 in backend.active)
            assert len(backend.active) == 1, backend.active

            h1_dup = call_open_file(conn, sample_a, "req1dup")
            pump_until(lambda: h1_dup in responses)
            assert responses[h1_dup] == 1, responses
            assert h1 not in backend.closed_handles, backend.closed_handles
            assert list(backend.active.keys()) == [h1], backend.active
            assert len(backend.opened_handles) == 1, backend.opened_handles

            # 2. Clicking a different file closes the first AppChooser instead of stacking.
            h2 = call_open_file(conn, sample_b, "req2")
            pump_until(lambda: h2 in backend.active and h1 in responses)
            assert h1 in backend.closed_handles, backend.closed_handles
            assert responses[h1] == 2, responses
            assert list(backend.active.keys()) == [h2], backend.active
            assert backend.max_concurrent == 1, f"max_concurrent={backend.max_concurrent}"

            # 3. Rapid burst of 4 clicks on distinct files still leaves only one chooser active.
            burst_files = []
            for i in range(4):
                p = runtime.parent / f"burst-{i}.pdf"
                p.write_bytes(f"%PDF-1.4\n%burst-{i}\n".encode())
                burst_files.append(p)
            burst_handles = [
                call_open_file(conn, p, f"burst{i}")
                for i, p in enumerate(burst_files)
            ]
            all_opened_handles = [h1, h2] + burst_handles
            try:
                pump_until(
                    lambda: len(backend.opened_handles) == 6
                    and len(backend.active) == 1
                    and len(responses) == 6,
                    timeout=6.0,
                )
            except AssertionError:
                raise AssertionError(
                    f"opened={len(backend.opened_handles)} active={list(backend.active)} "
                    f"closed={backend.closed_handles} responses={responses} "
                    f"max_concurrent={backend.max_concurrent}"
                )
            last_active = next(iter(backend.active))
            assert last_active in burst_handles, (last_active, burst_handles)
            superseded = [h for h in all_opened_handles if h != last_active]
            assert all(h in backend.closed_handles for h in superseded), backend.closed_handles
            assert all(responses.get(h) == 2 for h in superseded), responses
            assert backend.max_concurrent == 1, f"max_concurrent={backend.max_concurrent}"

            # 4. User cancelling the remaining chooser clears state; reopening the same file succeeds.
            backend._complete(last_active, 1)
            pump_until(lambda: last_active in responses and len(backend.active) == 0)
            assert responses[last_active] == 1, responses

            h_after = call_open_file(conn, sample_a, "after")
            pump_until(lambda: h_after in backend.active)
            assert list(backend.active.keys()) == [h_after], backend.active
            assert backend.max_concurrent == 1, f"max_concurrent={backend.max_concurrent}"
    finally:
        backend.close_all()
        conn.signal_unsubscribe(sub_id)

    print("PASS OpenURI single active AppChooser replacement and burst handling")


if __name__ == "__main__":
    binary = Path(sys.argv[1] if len(sys.argv) > 1 else "/usr/lib/xdg-desktop-portal").resolve(
        strict=True
    )
    exercise(binary)
