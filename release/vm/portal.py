"""Wait for the actual portal response, then exercise the file manager directly."""
from pathlib import Path
import sys

from gi.repository import Gio, GLib

path = Path(sys.argv[1])
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
loop = GLib.MainLoop()
responses = {}


def response(connection, sender, obj, interface, signal, values):
    responses[obj] = values.unpack()[0]
    loop.quit()


bus.signal_subscribe("org.freedesktop.portal.Desktop", "org.freedesktop.portal.Request",
                     "Response", None, None, Gio.DBusSignalFlags.NONE, response)
fds = Gio.UnixFDList.new()
with path.open("rb") as file:
    index = fds.append(file.fileno())
reply, _ = bus.call_with_unix_fd_list_sync(
    "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
    "org.freedesktop.portal.OpenURI", "OpenDirectory", GLib.Variant("(sha{sv})", ("", index, {})),
    None, Gio.DBusCallFlags.NONE, 30000, fds, None)
GLib.timeout_add_seconds(30, loop.quit)
loop.run()
if responses.get(reply.unpack()[0]) != 0:
    raise SystemExit("OpenDirectory failed or timed out")
bus.call_sync("org.freedesktop.FileManager1", "/org/freedesktop/FileManager1",
              "org.freedesktop.FileManager1", "ShowItems", GLib.Variant("(ass)", ([path.as_uri()], "")),
              None, Gio.DBusCallFlags.NONE, 30000, None)
