# Kanso OS Packages

**Zero AUR Dependency:** Kanso OS never pulls PKGBUILDs or metadata from `aur.archlinux.org` at build time, install time, or OS update time. Every package shipped outside Official Arch `[core]`/`[extra]`/`[multilib]` is maintained right here under `packages/` with a version-pinned, checksum-verified `PKGBUILD` pulling directly from its official upstream release or source repository, and built into `[kanso-local]` (offline ISO) and `[kanso]` (installed OS updates) against `SNAPSHOT_DATE` in `snapshot.env`.

## Pinned Local PKGBUILDs

### Distro Infrastructure & Custom Kanso Apps
* `kanso-mirrorlist/` — Generates `/etc/pacman.d/kanso-mirrorlist` pinned to `SNAPSHOT_DATE` from `snapshot.env`.
* `kanso-repo-config/` — Configures `[kanso]` above `[extra]` in `/etc/pacman.conf` and wires staged mirrorlists idempotently.
* `kanso-desktop-config/` — Packages `configs/` into `/etc/skel`, `/etc/`, `/usr/bin`, and `/usr/share/backgrounds`.
* `kanso-appimage/` — Packages `apps/kanso-appimage/` (native GTK3/Rust AppImage MIME handler, safe SquashFS/ISO9660 inspector, integrator, Thunar thumbnailer, and auto-prune systemd user unit).
* `kanso-audio-router/` — Packages `apps/kanso-audio-router/` (universal multichannel PipeWire audio router daemon and virtual surround/routing CLI).
* `kanso-flatpak/` — Packages `apps/kanso-flatpak/` (native GTK3/Rust Flatpak & Flathub MIME/URI handler for `.flatpakref`, `.flatpak`, `.flatpakrepo`, `flatpak+https://`, and `appstream://`, Acrylic installer, and `.flatpak` bundle Thunar thumbnailer).
* `kanso-launcher/` — Packages `apps/kanso-launcher/` (taskbar-attached GTK3/`gtk-layer-shell`/Rust app launcher).
* `kanso-notifications/` — Packages `apps/kanso-notifications/` (native Acrylic GTK3/`gtk-layer-shell`/GDBus/Rust `org.freedesktop.Notifications` daemon, floating toast overlay, and taskbar-attached adaptive Notification Center).
* `kanso-paint/` — Packages [Kanso Paint](../apps/kanso-paint/SPEC.md), a GTK3 image editor with editable objects, layers, filters and native `.kpaint` project support.
* `kanso-prompter/` — Packages `apps/kanso-prompter/` (standalone D-Bus-activated GTK3/Rust `org.gnome.keyring.SystemPrompter` for `oo7-daemon`).
* `kanso-screenshot-freeze/` — Native zero-copy C11 Wayland (`wlr-screencopy` + `wlr-layer-shell` + `wp_viewporter` + `libpng`) screen-freeze and region-crop helper for `kanso-screenshot`.
* `kanso-settings/` — Packages `apps/kanso-settings/` (unified GTK3/Rust settings hub).
* `kanso-share-picker/` — Packages `apps/kanso-share-picker/` (native Acrylic GTK3/Rust screen & window share picker for `xdg-desktop-portal-wlr` with live previews and multi-monitor layout map).
* `kanso-studio/` — Optional developer package for `apps/kanso-studio/` (interactive GTK3/Rust design-system reference gallery and shared `kanso-ui` crate; kept off the default ISO).
* `kanso-switcher/` — Packages `apps/kanso-switcher/` (horizontal rounded-preview GTK3/`gtk-layer-shell`/Rust Alt+Tab window switcher).
* `kanso-volume/` — Packages `apps/kanso-volume/` (taskbar-attached Acrylic GTK3/`gtk-layer-shell`/`libpulse`/Rust volume controller with per-app and master sliders).
* `kanso-calendar/` — Packages `apps/kanso-calendar/` (taskbar-attached Acrylic GTK3/`gtk-layer-shell`/Rust calendar, Plans with smart 24h time catch & glare, Timer with H/M/S presets, and offline `tzdata` World Zones).
* `kanso-window-menu/` — Packages `apps/kanso-window-menu/` (Acrylic GTK3/`gtk-layer-shell`/Wayfire IPC/Rust window header right-click context menu with Maximize/Restore, Comfort Size, Minimize, and Close).

### Patched Compositor, Shell, Portal & File Manager
* `wlroots0.20/` — Preserve completed Wayland-to-X11 drops until the target reads the selection. Run `scripts/tests/test-xwayland-drop.sh` after updates.
* `wayfire/` — Arch official `wayfire` (`0.11.0`) PKGBUILD + Kanso Acrylic Kawase shader (including opaque-view solid backing), ext-toplevel capture, scale mosaic, workspace edge gradient, snap/resize/comfort-size/window-menu IPC, mouse accel curves, portal DnD, clipboard persistence, live primary-selection toggle, layer-shell `xdg-activation` & workarea handoff, and XWayland popup role patches.
* `wayfire-plugins-extra/` — Official `wayfire-plugins-extra` (`0.11.2`) built against patched `wayfire 0.11.0`.
* `pixdecor/` — Pinned upstream `soreau/pixdecor` (`0.11.0.d74909d`) + Kanso symbolic icon, rounded corner/CSD/maximized outline, smooth bevel, asymmetric shadow, titlebar right-click menu, outer resize handle, and safe destructor patches.
* `satty/` — Arch official `satty` (`0.22.0`) PKGBUILD + Kanso `kanso-scroll-zoom-and-maximize.patch` (drops unused `libadwaita` feature, zooms on plain scrollwheel by default, and auto-maximizes large/fullscreen screenshots).
* `sfwbar/` — Pinned upstream `LBCrion/sfwbar` (`1.0_beta17`) + Kanso live DnD reorder (taskbar & tray), docked hover window previews & extruded surfaces, live appearance/geometry/outline tokens, taskbar pinning, context menus, volume/calendar/notifications/workspace widgets, and SNI `xdg-activation` patches.
* `slurp/` — Arch official `slurp` (`1.5.0`) PKGBUILD + Kanso `right-click-cancel.patch` (right-click immediately cancels region selection and only left-click starts/completes selection).
* `xdg-desktop-portal/` — Arch official `xdg-desktop-portal` (`1.22.1`) PKGBUILD + Kanso `open-uri-activation-token.patch` (forwards `OpenURI` Wayland `activation_token` even when target `.desktop` entries omit `StartupNotify=true`; see `docs/wayland-window-activation.md`).
* `thunar/` — Arch official `thunar` (`4.20.10`) PKGBUILD + Kanso row-spacing/highlight, auto-switch image preview, terminal menu, live toolbar drag-reorder, context-menu view switcher, compact/smooth-scrolling per-pane tabs (with new-tab button & no-switch right-click), preferences confirmations, and standalone right-pane preview details patches.
* `kanso-archives/` — Native Rust and GTK3 archive manager and Thunar archive plugin adapter. See [Kanso Archives](../apps/kanso-archives/SPEC.md).
* `xarchiver/` — Optional fallback. Arch official `xarchiver` (`0.5.4.27`) PKGBUILD + Kanso `kanso-portal-and-defaults.patch` (routes all file dialogs through `GtkFileChooserNative` / Thunar's `kanso` FileChooser portal, defaults to `zip` instead of single-file `bzip2`, excludes single-file compressors for directories/multi-file archives, and trashes existing archives on overwrite).

### Pinned Upstream Desktop, Font & Utility Packages (Zero AUR)
* `xfce-polkit/` — Pinned upstream `ncopa/xfce-polkit` (`0.3`) GTK3 PolicyKit agent.
* `phinger-cursors/` — Pinned upstream `phisch/phinger-cursors` (`2.2`) XCursor theme variants.
* `ttf-google-sans/` — Pinned upstream `googlefonts/googlesans` (`14.000`) official OFL variable font family (default UI font).
* `ttf-google-sans-flex/` — Pinned upstream `google/fonts` (`5.000`) official OFL 5-axis variable font family (`Google Sans Flex`).
* `ttf-google-sans-code/` — Pinned upstream `google/fonts` (`6.001`) official OFL variable monospace font family (`Google Sans Code`).
* `ttf-plus-jakarta-sans/` — Pinned upstream `tokotype/PlusJakartaSans` (`2.7.1`) OFL font family.
* `ttf-geist/` — Pinned upstream `vercel/geist-font` (`1.9.2`) OFL font family.
* `ttf-outfit/` — Pinned upstream `Outfitio/Outfit-Fonts` (`1.1`) OFL font family.
* `paru/` — Pinned upstream `Morganamilo/paru` (`2.2.1`) built from GitHub release tarball as an optional user convenience tool.

### Live-ISO-Only Packages (`# kanso:live-only`)
* `calamares/` — Pinned upstream `Calamares/calamares` (`3.4.3`) from Codeberg releases; included **only** in `[kanso-local]` on the live ISO and purged via `pacman -Rns` during install cleanup.

Every `target` package built here must pass `scripts/lint.py` (zero GNOME/KDE target bleed & zero `aur.archlinux.org` references) and `scripts/check-pkg-deps.sh`.
