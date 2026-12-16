"""Regression tests for sfwbar language widget IPC reconnect and Wayfire buffered IPC writes."""

from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]


class LanguageWidgetIpcTests(unittest.TestCase):
    def test_sfwbar_reconnect_patch_wired_in_pkgbuild(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'wayfire-ipc-reconnect.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/wayfire-ipc-reconnect.patch"', pkgbuild
        )

    def test_sfwbar_reconnects_and_refreshes_keyboard_state(self) -> None:
        patch = (
            REPO_ROOT / "packages/sfwbar/wayfire-ipc-reconnect.patch"
        ).read_text(encoding="utf-8")
        self.assertIn("WF_WS_EVENT_RCVBUF", patch)
        self.assertIn("setsockopt(event_fd, SOL_SOCKET, SO_RCVBUF", patch)
        self.assertIn("wf_ws_connect_event_socket", patch)
        self.assertIn("wf_ws_schedule_reconnect", patch)
        self.assertIn("wf_ws_reconnect_cb", patch)
        self.assertIn("wayfire_workspaces_refresh_keyboard_state", patch)
        self.assertIn('wf_ws_oneshot_call("wayfire/get-keyboard-state", NULL)', patch)
        self.assertIn('wf_ws_oneshot_call("wayfire/set-keyboard-state", req)', patch)
        self.assertIn("input_layout_set(wf_layout_list[index])", patch)

    def test_wayfire_buffered_ipc_write_patch_wired_in_pkgbuild(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/wayfire/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'ipc-buffered-write.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/ipc-buffered-write.patch"', pkgbuild
        )

    def test_wayfire_ipc_queues_frames_on_eagain_instead_of_disconnecting(self) -> None:
        patch = (
            REPO_ROOT / "packages/wayfire/ipc-buffered-write.patch"
        ).read_text(encoding="utf-8")
        self.assertIn("WL_EVENT_WRITABLE", patch)
        self.assertIn("flush_write_buffer", patch)
        self.assertIn("EAGAIN", patch)
        self.assertIn("EWOULDBLOCK", patch)
        self.assertIn("MSG_NOSIGNAL", patch)
        self.assertIn("MAX_WRITE_QUEUE_BYTES", patch)
        self.assertIn("listen(fd, 64);", patch)


if __name__ == "__main__":
    unittest.main()
