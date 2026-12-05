# Kanso OS Packages

This directory contains:

* **`aur-packages.txt`** — Unpatched upstream AUR packages compiled into `[kanso-local]` and GitHub `[kanso]` against the snapshot date in `snapshot.env`.
* **Custom PKGBUILDs:**
  * `wayfire/` — Arch official `wayfire` (`0.11.0-1.2`) PKGBUILD + `acrylic-kawase.patch` (live-tunable full-resolution Acrylic shader on `plugins/blur/blur-base.cpp` and `metadata/blur.xml`).
  * `wayfire-plugins-extra/` — Official `wayfire-plugins-extra` (`0.11.2`) built against patched `wayfire 0.11.0`.
  * `pixdecor/` — Isolated `pixdecor` (`0.11.0.d74909d`) window decoration plugin built against patched `wayfire 0.11.0`.
  * `kanso-mirrorlist/` — Generates `/etc/pacman.d/kanso-mirrorlist` pinned to `SNAPSHOT_DATE` from `snapshot.env`.
  * `kanso-repo-config/` — Configures `[kanso]` above `[extra]` in `/etc/pacman.conf` and wires staged mirrorlists idempotently.
  * `kanso-desktop-config/` — Packages `configs/` into `/etc/skel`, `/etc/`, `/usr/bin`, and `/usr/share/backgrounds` (Stage 2).
  * `kanso-launcher/` — Packages `apps/kanso-launcher/` (taskbar-attached GTK3/`gtk-layer-shell`/Rust app launcher).
  * `kanso-prompter/` — Packages `apps/kanso-prompter/` (standalone D-Bus-activated GTK3/Rust `org.gnome.keyring.SystemPrompter` for `oo7-daemon`).
  * `kanso-settings/` — Packages `apps/kanso-settings/` (Stage 5).
  * `kanso-switcher/` — Packages `apps/kanso-switcher/` (horizontal rounded-preview GTK3/`gtk-layer-shell`/Rust Alt+Tab window switcher).
  * `thunar/` — Arch official `thunar` (`4.20.10-1.6`) PKGBUILD + `row-highlight-spacing.patch` (preserves GTK3 CSS translucent selections and `border-bottom` row gaps alongside semi-transparent user-applied per-folder highlight colors with smooth hover/selection-to-background-or-transparent gradients, bold selected file/folder names, and instant apply/reset redraws in Details, Icon, and Compact views).
  * `ttf-google-sans/` — Packages the official Google Fonts OFL `Google Sans` variable font family (`v14.000`).

Every `target` package built here must pass `scripts/check-pkg-deps.sh` (zero GNOME/KDE dependency bleed).
