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
2. **Native-GIO desktop-activation overlay & inotify sync (`kanso-desktop-config`):**
   Non-sandboxed native browsers and file managers (such as Arch's native `firefox` and `thunar`) call GLib's `g_app_info_launch_uris()` directly in-process rather than routing through `xdg-desktop-portal`. To cover native callers too—without forking `[core]` `glib2` or injecting `LD_PRELOAD`—Kanso runs `/usr/lib/kanso/kanso-sync-desktop-activation.py` at session start (`kanso-session`) and automatically on filesystem changes via `kanso-desktop-activation-sync.path`:
   * **System & Flatpak entries:** Mirrors only GUI URI/D-Bus handler `.desktop` files (`Type=Application`, `Hidden!=true`, `Terminal!=true`, `MimeType=` or `DBusActivatable=true`) lacking `StartupNotify=true` into `~/.local/state/kanso/desktop-activation/applications/` with `StartupNotify=true` inside `[Desktop Entry]`. That state directory is prepended ahead of Flatpak exports in `XDG_DATA_DIRS` (and below `~/.local/share`) via `90-kanso-activation` (systemd user-environment-generator), `/etc/profile.d/z90-kanso-activation.sh`, and `kanso-session`. Upstream updates refresh the mirror automatically, and uninstalled or fixed upstream entries are pruned.
   * **Self-rewriting user entries (`~/.local/share/applications/`):** Standalone binaries such as non-Flatpak Telegram/`TSupport` write `.desktop` files directly into `$XDG_DATA_HOME/applications` (which always outranks `XDG_DATA_DIRS`). The sync helper patches regular files there in-place **only when `StartupNotify=` is absent**, respecting explicit user-written `StartupNotify=false` and `X-Kanso-Keep-StartupNotify=true`.
   * Keeping `packages/xdg-desktop-portal/` alongside the overlay provides belt-and-suspenders coverage for sandboxed `OpenURI` callers (even for explicit `StartupNotify=false` user entries or before a session `XDG_DATA_DIRS` reload).
3. **Spec-clean AppImage desktop entries (`apps/kanso-appimage/`):**
   `kanso-appimage` emits `StartupNotify=true` by default for non-terminal GUI AppImages when the embedded `.desktop` file omits `StartupNotify=` (while preserving any explicit embedded value and skipping `Terminal=true` tools).

### Cost & Trade-Off Analysis: Why Overlay + `xdg-desktop-portal` (`[extra]`) Instead of `glib2` (`[core]`) or `LD_PRELOAD`

Patching GLib (`gio/gdesktopappinfo.c`) directly—or interposing `libgio-2.0.so` via `LD_PRELOAD`—would intercept `GDesktopAppInfo` in-process. Kanso OS **deliberately avoids both** for concrete operational reasons:

| Dimension | Patching `glib2` (`[core]`) | `LD_PRELOAD` GIO shim | `xdg-desktop-portal` (`[extra]`) + `XDG_DATA_DIRS` overlay |
| --- | --- | --- | --- |
| **Pacman repo precedence** | `/etc/pacman.conf` places `[kanso]` **below `[core]` and above `[extra]`** by policy; a `[kanso]` `glib2` would be shadowed by `[core]` unless Kanso weakened its repo ordering invariant. | N/A (separate wrapper/library). | `[kanso]` already takes precedence over `[extra]`, matching existing patched packages (`wayfire`, `sfwbar`, `thunar`). |
| **Packaging & runtime risk** | Split package (`glib2`, `glib2-devel`, `glib2-docs`), heavy build/introspection chain, frequent `[core]` updates, and system-wide shared-library ABI risk. | Global `LD_PRELOAD` causes `ELFCLASS64` errors in 32-bit/Steam/Wine processes, missing-file noise in Flatpak sandboxes, and anti-cheat friction; scoped `LD_PRELOAD` only covers wrapped apps. | Tiny ~1.9 MB standalone Meson daemon + pure-Python `inotify` `.path` sync; zero `LD_PRELOAD`, zero `[core]` ABI surface, untouched `/usr/share` & `/var/lib/flatpak` files. |
| **Coverage** | Covers all GIO callers (`OpenURI`, Firefox, Thunar, `gio launch`). | Covers only apps launched with the preload shim. | Covers both sandboxed `OpenURI` callers (Chrome/Flatpaks) **and** native GIO callers (Firefox, Thunar, `gio launch`) across pacman, Flatpak, AppImage, and self-writing user `.desktop` files. |

**Upstream drop criterion:** Drop `packages/xdg-desktop-portal/` and the desktop-activation sync helper once upstream GLib decouples Wayland `XDG_ACTIVATION_TOKEN` / D-Bus `activation-token` forwarding from legacy X11 `StartupNotify=true`.

---

## 2. Layer-Shell Notification Clicks Rejected by Wayfire (`xdg-activation-v1` Seat Check)

### Root Cause
Layer-shell notification surfaces that mint an `xdg-activation-v1` token by calling `token->set_surface(wl_surface)` without `token->set_serial(serial, wl_seat)` — including Kanso OS's native `kanso-notifications` daemon (`apps/kanso-notifications/crates/kanso-notifications-ui/src/activation_bridge.c`, replacing the earlier `swaync` `src/xdg_activation.vala` implementation which exhibited the same pattern) — are rejected by stock Wayfire.

Wayfire's stock `plugins/protocols/xdg-activation.cpp` unconditionally rejects any token where `token->seat == nullptr` (`Not registering activation token, seat was not supplied` / `Denying focus request, token was rejected at creation`), even with `check_surface = false`. As a result, clicking a notification toast or Notification Center item delivers `ActionInvoked` / `ActivationToken`, but Wayfire drops the subsequent `xdg_activation_v1.activate()` focus request.

### Kanso OS Solution & Trade-Off Analysis
Kanso patches Wayfire (`packages/wayfire/xdg-activation-layer-shell.patch`) to add `[xdg-activation] allow_layer_shell_without_seat = true` (default `true`), accepting seatless tokens **only** when `token->surface` resolves to a currently **mapped `wlr_layer_surface_v1`** on the **`TOP` or `OVERLAY`** layer (such as `kanso-notifications` floating toasts, the Notification Center, or `sfwbar`'s layer-shell fallback when no seat serial is available), recording acceptance at `new_token` time via `token->data` so hiding a toast or closing the Center on click does not invalidate the token before the target app redeems it.

* **Zero background focus-stealing downside:** Normal `xdg_toplevel` application windows (and `BACKGROUND`/`BOTTOM` layer surfaces such as wallpapers) still require a wlroots-validated `wl_seat` + input event `serial`.
* **Consistent shell coverage:** Keeps notification and overlay click-to-focus reliable across GTK3 `gtk-layer-shell` clients without fragile GTK private-serial plumbing.

**Drop criterion:** Once `kanso-notifications` (and any other `TOP`/`OVERLAY` layer-shell activators) bind `wl_seat` and supply `set_serial(serial, seat)` on every activation click, `allow_layer_shell_without_seat` can be flipped off or dropped during a future Wayfire rebase.

---

## 3. `sfwbar` System Tray (SNI / DBusMenu) Missing `ProvideXdgActivationToken`

### Root Cause
Upstream `sfwbar` (`1.0_beta17`) has no `xdg-activation-v1` client support in its StatusNotifierItem tray host. Clicking a tray context menu item (`src/snimenu.c`, `com.canonical.dbusmenu.Event("clicked")`, e.g. **"Open Telegram"**) or clicking a tray icon (`src/gui/trayitem.c`, `org.kde.StatusNotifierItem.Activate`) dispatches the D-Bus call without ever calling `org.kde.StatusNotifierItem.ProvideXdgActivationToken(token)`. Background or minimized Wayland clients (such as Qt6/Telegram) then fall back to self-activation without a valid token, which wlroots/Wayfire rejects.

### Kanso OS Solution
`packages/sfwbar/sni-xdg-activation.patch` adds a Wayland `xdg-activation-v1` helper (`src/xdgactivation.c`) that tracks the default `wl_seat`'s pointer/keyboard/touch input serials and keyboard focus surface:

* Before dispatching `com.canonical.dbusmenu.Event("clicked")` (`src/snimenu.c`) or `Activate` / `SecondaryActivate` / `ContextMenu` (`src/gui/trayitem.c`), `sfwbar` mints a fresh `xdg_activation_token_v1` (using `set_serial` with the real seat/input serial, attaching `set_surface` only when that surface holds keyboard focus so wlroots accepts keyboard-none panel clicks, with a mapped layer-shell fallback when no serial is available).
* `sfwbar` sends `ProvideXdgActivationToken(token)` first and invokes the menu/tray D-Bus method in its async completion callback (caching `UnknownMethod` per SNI item so legacy tray clients that do not implement `ProvideXdgActivationToken` skip it on subsequent clicks).

**Upstream drop criterion:** Drop `packages/sfwbar/sni-xdg-activation.patch` if upstream `sfwbar` implements native `xdg-activation-v1` + `ProvideXdgActivationToken` support for SNI and DBusMenu activations.

---

## 4. Quick Verification Commands

```bash
# 1. Verify OpenURI forwards activation-token + desktop-startup-id to DBusActivatable apps (e.g. Telegram tg://)
dbus-monitor --session "interface='org.freedesktop.Application'"
# Clicking "Open Telegram to confirm" in a Telegram Login Widget should show:
#   member=Open -> array [ string "tg://..." ] array [ dict entry("desktop-startup-id" ...) dict entry("activation-token" ...) ]

# 2. Verify notification activation in kanso-notifications (after Wayfire session restart)
notify-send -a "Test" --action="default=Focus" "Activation test" "Click to verify kanso-notifications token acceptance"
```
