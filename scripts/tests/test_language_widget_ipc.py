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
        # Linux AF_UNIX ignores SO_RCVBUF. Require a nonblocking, verified
        # subscription and an independent command path with readback.
        self.assertNotIn("SO_RCVBUF", patch)
        self.assertIn("SOCK_NONBLOCK", patch)
        self.assertIn('wf_ws_health("syncing")', patch)
        self.assertIn('wf_ws_health("ready")', patch)
        self.assertIn("wf_ws_timeout", patch)
        self.assertIn("wf_ws_connect_event_socket", patch)
        self.assertIn("wf_ws_schedule_reconnect", patch)
        self.assertIn("wf_ws_reconnect_cb", patch)
        self.assertIn("wayfire_workspaces_refresh_keyboard_state", patch)
        self.assertIn("g_task_run_in_thread(task, wf_ws_keyboard_worker)", patch)
        worker = patch.split("+static void wf_ws_keyboard_worker (", 1)[1].split("+done:", 1)[0]
        get = 'wf_ws_send_req(fd, "wayfire/get-keyboard-state", NULL)'
        put = 'wf_ws_send_req(fd, "wayfire/set-keyboard-state", req)'
        self.assertEqual(worker.count(put), 1)
        self.assertLess(worker.index(get), worker.index(put))
        self.assertLess(worker.index(put), worker.rindex(get))
        self.assertIn("wf_ws_handle_keyboard_state(job->state)", patch)
        self.assertIn("input_layout_set(lay)", patch)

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
