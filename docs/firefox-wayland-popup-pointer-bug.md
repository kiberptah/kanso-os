# Firefox Wayland Context Menu RMB-Hold Pointer Misrouting (Upstream Repo State)

**Last verified:** `2026-12-11` (Kanso OS `SNAPSHOT_DATE="2026/11/27"`)

---

## 1. Symptom

In Firefox on native Wayland (`MOZ_ENABLE_WAYLAND=1`), right-clicking to open a context menu and **holding the right mouse button (RMB)** while dragging along the menu list causes hover highlights to move across **Firefox's main window** (especially noticeable with `sidebar.verticalTabs = true`, where vertical tabs highlight as the cursor moves down the menu) rather than highlighting the hovered context menu items.

* The highlight tracks raw cursor movement in pixels projected from `(0, 0)` of the popup onto `(0, 0)` of the main Firefox window, so it does not align 1:1 with the context menu items.
* Releasing RMB ends the misrouting and normal menu interaction resumes.
* Native GTK3 menus (e.g., Thunar `GtkMenu`) are **not** affected.

---

## 2. Root Cause Summary

1. **Firefox opens context menus on RMB press** on Linux (`ui.context_menus.after_mouseup = false`) and skips `gdk_pointer_grab()` / `gdk_seat_grab()` on Wayland (`nsWindow::CaptureRollupEvents()` in `widget/gtk/nsWindow.cpp`).
2. **GTK3 holds an implicit pointer grab** (`owner_events = FALSE`) on Firefox's main window from `GDK_BUTTON_PRESS` until `GDK_BUTTON_RELEASE` (`gdk/gdkwindow.c`).
3. **Wayfire** (matching Mutter, Weston, and `labwc`) retargets the Wayland pointer onto the context menu `xdg_popup` while the button is held and sends `wl_pointer.motion` in **popup-local `(x, y)`** coordinates.
4. **GTK3's `proxy_pointer_event()`** redirects those motion events back to the implicitly-grabbed main window without cross-surface coordinate translation, delivering popup-local `(x, y)` directly to Firefox's top-left window area.

---

## 3. State of Dependent Repositories

| Repository / Component | Version / State (as of `2026-12-11`) | Fix Status | Reference |
| :--- | :--- | :--- | :--- |
| **`GNOME/gtk` (`gtk-3-24`)** | Fix merged `2026-06-18`; **unreleased** (next GTK3 point release planned for **March 2027**) | **Fixed upstream** (port of GTK4's `!9028`) | [GNOME/gtk!9956](https://gitlab.gnome.org/GNOME/gtk/-/merge_requests/9956), [GNOME/gtk!9028](https://gitlab.gnome.org/GNOME/gtk/-/merge_requests/9028) |
| **Arch Linux `[extra]/gtk3`** (`archlinux/packaging/packages/gtk3`) | `1:3.24.52-2` (built `2026-10-02`, matches Kanso `SNAPSHOT_DATE="2026/11/27"`) | **Not yet fixed** — does not carry `!9956` backport; no open Arch packaging issue | [Arch extra/gtk3](https://archlinux.org/packages/extra/x86_64/gtk3/) |
| **Mozilla Firefox** (`mozilla-firefox/firefox`, `Core::Widget: Gtk`) | `161.0-1` (Kanso snapshot) / `162.0-1` (Arch `[extra]` latest) | **Closed (`RESOLVED/MOVED` to GTK3)** — maintainers confirmed no Firefox-side fix; relies on GTK3 `!9956` | [Bug 1984812](https://bugzilla.mozilla.org/show_bug.cgi?id=1984812) (dups: `1987057`, `1993660`, `2001910`, `2017799`, `2035185`, `2040510`, `2045630`, `2074910`, `2080428`) |
| **Wayfire** (`WayfireWM/wayfire` & `packages/wayfire/`) | `0.11.0-1.58` | **Not a Wayfire bug** — PR `#3022` (`f058fdab3e`, fixing `#2966`) intentionally retargets implicit grabs onto `xdg_popup` surfaces (matching Mutter/Weston/`labwc#533`) so native GTK3 menus work | [Wayfire #2966](https://github.com/WayfireWM/wayfire/issues/2966), [labwc #533](https://github.com/labwc/labwc/pull/533) |
| **Fedora `rpms/gtk3` (rawhide)** | Downstream patch shipped | **Backported** (reference patch if Kanso OS ever needs an interim `packages/gtk3` override) | [`9956_pointer_focus.patch`](https://src.fedoraproject.org/rpms/gtk3/blob/rawhide/f/9956_pointer_focus.patch) |
| **Debian `gtk+3.0`** | Backport requested `2026-10-23` | **Pending** | [Debian #1151600](https://bugs.debian.org/cgi-bin/bugreport.cgi?bug=1151600) |

---

## 4. Kanso OS Workaround & Resolution Criteria

* **Current Kanso OS posture:** Do **not** fork `[extra]/gtk3` in `packages/` unless this becomes a release blocker, and do **not** weaken Wayfire's popup grab retargeting (which is required for native GTK3 menus and would only partially hide the symptom anyway).
* **User workaround (`about:config`):** Set `ui.context_menus.after_mouseup` to `true` so context menus open on RMB release instead of press.
* **When to close this note:** Once Arch `[extra]/gtk3` either backports `GNOME/gtk!9956` or updates to the March 2027 GTK3 release (`3.24.53+`) and Kanso OS bumps `SNAPSHOT_DATE` past that package date.
