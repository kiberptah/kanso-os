# Wayland Window Activation Architecture & Maintenance Trade-Offs

Under Wayland, background applications cannot arbitrarily raise or focus themselves. Cross-application focus transfer (clicking a desktop notification, clicking a `tg://` / `discord://` / `magnet:` link in a browser, or handing off an OAuth login confirmation to a native/Flatpak client) relies on the **`xdg-activation-v1`** protocol.

Kanso OS resolves two distinct upstream gaps in the Linux Wayland activation pipeline while preserving strict focus-stealing protection for regular windows and avoiding high-maintenance `[core]` package forks.

---

## 1. Browser / Portal `OpenURI` Drops `activation_token` (GLib `StartupNotify=true` Gate)

### Root Cause
When a browser or sandboxed app invokes `org.freedesktop.portal.OpenURI.OpenURI` (for example, clicking **"Open Telegram to confirm"** in a Telegram Login Widget popup, which opens `tg://resolve?...`), the caller correctly mints a Wayland `xdg-activation-v1` token and passes it in `options["activation_token"]`.

`xdg-desktop-portal` attaches that token to `XdpAppLaunchContext` (`get_startup_notify_id`) and launches the target `.desktop` entry via GLib's `g_app_info_launch_uris()`. However, GLib (`gio/gdesktopappinfo.c`) still gates **both** launch paths on the legacy X11 `StartupNotify=true` key (`info->startup_notify`):

* **D-Bus launch (`DBusActivatable=true`, e.g. `org.telegram.desktop`):** `g_desktop_app_info_make_platform_data()` skips adding `"activation-token"` and `"desktop-startup-id"` and sends an empty `platform_data` dict (`array []`) to `org.freedesktop.Application.Open`.
* **Spawn launch (`Exec=`, e.g. Discord, Obsidian, qBittorrent, `mpv`, AppImages):** `g_desktop_app_info_launch_uris_with_spawn()` skips injecting `XDG_ACTIVATION_TOKEN` and `DESKTOP_STARTUP_ID` into the child environment.

Historically, `StartupNotify=true` opted an X11 app into a busy-cursor notification that hung for 30 seconds if the app failed to acknowledge it, so many modern apps omit the key or explicitly set `StartupNotify=false` (e.g. qBittorrent). On Wayland, passing an unused `XDG_ACTIVATION_TOKEN` has no busy-cursor side effect—it simply expires harmlessly—yet GLib silently drops the token for every app without `StartupNotify=true`.

### Kanso OS Solution
1. **Patched `xdg-desktop-portal` (`packages/xdg-desktop-portal/open-uri-activation-token.patch`):**
   In `src/open-uri.c` (`launch_application_with_uri()`), whenever the caller passes a non-empty `activation_token` and the target `.desktop` file does not declare `StartupNotify=true`:
   * For `DBusActivatable=true` (non-terminal) desktop entries with a valid D-Bus name, `xdg-desktop-portal` invokes `org.freedesktop.Application.Open` directly with `"activation-token"` and `"desktop-startup-id"` populated in `platform_data`.
   * For standard `Exec=` entries, `xdg-desktop-portal` sets `XDG_ACTIVATION_TOKEN` and `DESKTOP_STARTUP_ID` directly on `GAppLaunchContext` before calling `g_app_info_launch_uris()`.
   * Desktop entries that already set `StartupNotify=true` stay on the unmodified upstream GLib path.
2. **Spec-clean AppImage desktop entries (`apps/kanso-appimage/`):**
   `kanso-appimage` emits `StartupNotify=true` by default for non-terminal GUI AppImages when the embedded `.desktop` file omits `StartupNotify=` (while preserving any explicit embedded value and skipping `Terminal=true` tools).

### Cost & Trade-Off Analysis: Why `xdg-desktop-portal` (`[extra]`) Instead of `glib2` (`[core]`)

Patching GLib (`gio/gdesktopappinfo.c`) directly would cover every `GDesktopAppInfo` caller on the system, not just `xdg-desktop-portal`. Kanso OS **deliberately does not fork `glib2`** for four concrete reasons:

| Dimension | Patching `glib2` (`[core]`) | Patching `xdg-desktop-portal` (`[extra]`) |
| --- | --- | --- |
| **Pacman repo precedence** | `/etc/pacman.conf` places `[kanso]` **below `[core]` and above `[extra]`** by policy; a `[kanso]` `glib2` would be shadowed by `[core]` unless Kanso weakened its repo ordering invariant. | `[kanso]` already takes precedence over `[extra]`, matching existing patched packages (`wayfire`, `sfwbar`, `thunar`). |
| **Packaging footprint** | Split package (`glib2`, `glib2-devel`, `glib2-docs`), heavy build/introspection chain (`gobject-introspection`, `gi-docgen`, `sysprof`), slow builds, and strict `glib2` = `glib2-devel` version lockstep. | Single ~1.9 MB standalone Meson C daemon that builds in seconds. |
| **Upgrade / ABI risk** | Foundational shared library (`libglib-2.0.so`, `libgio-2.0.so`) linked by almost every GUI/system binary; frequent `[core]` security/bugfix updates. | Standalone D-Bus daemon with infrequent releases and zero shared-library ABI surface. |
| **Remaining boundary** | Covers all GIO callers (`OpenURI`, `gio launch`, Thunar, GTK apps). | Covers all browser/Flatpak `OpenURI` / `OpenFile` / `AppChooser` handoffs; direct non-portal `GDesktopAppInfo` launches still rely on `StartupNotify=true` in the target `.desktop` file until upstream GLib decouples `XDG_ACTIVATION_TOKEN` from `StartupNotify`. |

**Upstream drop criterion:** Drop `packages/xdg-desktop-portal/` once upstream GLib or `xdg-desktop-portal` forwards Wayland `XDG_ACTIVATION_TOKEN` / `activation-token` independently of legacy `StartupNotify=true`.

---

## 2. `swaync` Notification Clicks Rejected by Wayfire (`xdg-activation-v1` Seat Check)

### Root Cause
When clicking a notification popup or action in `swaync` (`0.12.6`, `src/xdg_activation.vala`), `XdgActivationHelper.get_token()` sets `token->set_surface(wl_surface)` and commits the token **without calling `token->set_serial(serial, wl_seat)`**.

Wayfire's stock `plugins/protocols/xdg-activation.cpp` unconditionally rejects any token where `token->seat == nullptr` (`Not registering activation token, seat was not supplied` / `Denying focus request, token was rejected at creation`), even with `check_surface = false`. As a result, clicking any notification in `swaync` (Telegram, Discord, browsers, etc.) delivers `ActionInvoked`, but Wayfire drops the subsequent `xdg_activation_v1.activate()` focus request.

### Kanso OS Solution & Trade-Off Analysis
Kanso patches Wayfire (`packages/wayfire/xdg-activation-layer-shell.patch`) to add `[xdg-activation] allow_layer_shell_without_seat = true` (default `true`), accepting seatless tokens **only** when `token->surface` resolves to a currently **mapped `wlr_layer_surface_v1`** on the **`TOP` or `OVERLAY`** layer (such as `swaync` notification toasts and its control center), recording acceptance at `new_token` time via `token->data` so `hide-on-action` surface destruction does not invalidate the token before the target app redeems it.

* **Zero background focus-stealing downside:** Normal `xdg_toplevel` application windows (and `BACKGROUND`/`BOTTOM` layer surfaces such as wallpapers) still require a wlroots-validated `wl_seat` + input event `serial`.
* **Lower maintenance cost than forking `swaync`:** Kanso already maintains `packages/wayfire/` and avoids adding a separate GTK4/Vala/libadwaita `packages/swaync/` package just for one Vala patch.

**Upstream drop criterion:** Once upstream `swaync` binds `wl_seat` and supplies `set_serial(serial, seat)` in `src/xdg_activation.vala`, `allow_layer_shell_without_seat` can be flipped off or dropped during a future Wayfire rebase.

---

## 3. Quick Verification Commands

```bash
# 1. Verify OpenURI forwards activation-token + desktop-startup-id to DBusActivatable apps (e.g. Telegram tg://)
dbus-monitor --session "interface='org.freedesktop.Application'"
# Clicking "Open Telegram to confirm" in a Telegram Login Widget should show:
#   member=Open -> array [ string "tg://..." ] array [ dict entry("desktop-startup-id" ...) dict entry("activation-token" ...) ]

# 2. Verify notification activation in swaync (after Wayfire session restart)
notify-send -a "Test" --action="default=Focus" "Activation test" "Click to verify swaync token acceptance"
```
